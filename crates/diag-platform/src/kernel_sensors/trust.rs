//! Verify the official x64 release before the first DLL or SCM load.
//! Inventory and activation use the same immutable module bytes. The
//! driver's signature checks remain mandatory even after user review.
mod installer;
mod system;
use diag_model::{ModuleTrust, PawnioModuleInfo, PawnioStatus};
pub use installer::run_pawnio_installer;
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};
pub(in crate::kernel_sensors) use system::program_files;
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND},
        Security::{Cryptography::CryptHashCertificate2, WinTrust::*},
        Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_SHARE_READ, FILE_SHARE_WRITE,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

// These pins cover entire files, including the Authenticode certificate table.
// See docs/kernel-sensors.md for the exact official packages and update policy.
const DLL_21: &str = "5af38af0b002a4f50e7e2ff94af6139162ac03677cc73811bf0ac11e0616c5e9";
const DLL_22: &str = "d71f62627d66983bb9f5b1c269f27bcd8c1b8a46e794377a6330f84c198f4443";
const SYS_21: &str = "f92de04e5a02256e86ffa1b4252fe669282198b7329227f40e51bca9267d133d";
const SYS_22: &str = "fca6e7d58b0cf38dbb913a2b9e532f48629145d395f454b16a9f58e97b8d3940";
pub use diag_model::PAWNIO_MODULES as MODULES;
type Result<T> = std::result::Result<T, PawnioStatus>;

pub const PORTABLE_FILES: [&str; 8] = [
    "PawnIOLib.dll",
    "PawnIO.sys",
    MODULES[0].0,
    MODULES[1].0,
    MODULES[2].0,
    MODULES[3].0,
    MODULES[4].0,
    MODULES[5].0,
];

/// Validate the local kit without contacting SCM or executing a DLL. All six
/// modules are required for a complete kit, while sessions permit subsets.
pub fn check_portable_files(exe_dir: &Path) -> std::result::Result<(), PawnioStatus> {
    let assets = Assets::open(exe_dir, Source::Portable, None)?;
    if assets.modules.len() != MODULES.len() {
        return Err(PawnioStatus::DriverFilesMissing);
    }
    if !assets.unlisted.is_empty() {
        return Err(PawnioStatus::UnlistedModules {
            modules: assets.unlisted,
        });
    }
    Ok(())
}

fn failed(why: &str) -> PawnioStatus {
    PawnioStatus::SignatureOrTrustError {
        reason: format!("PawnIO:{why}"),
    }
}
fn file_error(e: io::Error) -> PawnioStatus {
    if e.kind() == io::ErrorKind::NotFound {
        PawnioStatus::DriverFilesMissing
    } else {
        failed(&format!("Asset:{:?}", e.kind()))
    }
}

fn hash(bytes: &[u8]) -> Result<String> {
    let mut digest = [0u8; 32];
    let mut length = digest.len() as u32;
    // SAFETY: the input is bounded before this call. The output buffer is
    // writable for exactly the specified size and no pointers are retained.
    unsafe {
        CryptHashCertificate2(
            w!("SHA256"),
            0,
            None,
            Some(bytes),
            Some(digest.as_mut_ptr()),
            &mut length,
        )
    }
    .map_err(|_| failed("SHA256"))?;
    if length != 32 {
        return Err(failed("SHA256Length"));
    }
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

fn verified_signature(path: &Path, file: &File) -> Result<()> {
    let name = HSTRING::from(path.as_os_str());
    let mut subject = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(name.as_ptr()),
        hFile: HANDLE(file.as_raw_handle()),
        ..Default::default()
    };
    let mut policy = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &mut subject,
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    // SAFETY: the discriminant matches the file union. Name, pinned file
    // handle, subject and mutable state all live across both synchronous calls.
    let status = unsafe { WinVerifyTrust(HWND::default(), &mut policy, (&raw mut data).cast()) };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    // SAFETY: always release provider state, even after a failed verification.
    unsafe { WinVerifyTrust(HWND::default(), &mut policy, (&raw mut data).cast()) };
    if status != 0 {
        return Err(failed(&format!("Authenticode:0x{status:08X}")));
    }
    Ok(())
}

fn pin(path: &Path, dir: bool) -> Result<File> {
    pin_with_limit(path, dir, 2 << 20)
}

fn pin_with_limit(path: &Path, dir: bool, limit: u64) -> Result<File> {
    let mut opts = OpenOptions::new();
    if dir {
        opts.access_mode(0)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0);
    } else {
        opts.read(true)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
    }
    let file = opts.open(path).map_err(file_error)?;
    let meta = file.metadata().map_err(file_error)?;
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        || (if dir {
            !meta.is_dir()
        } else {
            !meta.is_file() || meta.len() == 0 || meta.len() > limit
        })
    {
        return Err(failed("UnsafeAsset"));
    }
    Ok(file)
}

fn contents(file: &File) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take((2 << 20) + 1)
        .read_to_end(&mut bytes)
        .map_err(file_error)?;
    if bytes.is_empty() || bytes.len() > 2 << 20 {
        return Err(failed("AssetSize"));
    }
    Ok(bytes)
}

fn signed(path: &Path, allowed: &[&str], name: &str) -> Result<(File, String)> {
    let file = pin(path, false)?;
    let digest = hash(&contents(&file)?)?;
    if !allowed.contains(&digest.as_str()) {
        return Err(failed(&format!("Unrecognized:{name}")));
    }
    verified_signature(path, &file)?;
    Ok((file, digest))
}

fn pin_tree(root: &Path, pins: &mut Vec<File>) -> Result<()> {
    for dir in root
        .ancestors()
        .filter(|d| d.parent().is_some())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        pins.push(pin(dir, true)?);
    }
    Ok(())
}

// A stale service name and directory suffix do not establish ownership.
// Only recover a previous local kit when its matching pc-diag executable
// is still present and identical to this exact build. Never follow links,
// access mapped drives or load the executable to compare it.
pub(super) fn verified_missing_local_driver(image: &Path) -> bool {
    use windows::Win32::{
        Storage::FileSystem::GetDriveTypeW,
        System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE},
    };
    let Some(root) = image.ancestors().nth(3) else {
        return false;
    };
    let Some(folder) = image.parent() else {
        return false;
    };
    let Some(drive) = image.ancestors().last().filter(|p| p.is_absolute()) else {
        return false;
    };
    let drive = HSTRING::from(drive.as_os_str());
    // SAFETY: the root of a normalized drive-letter path is NUL-terminated.
    let kind = unsafe { GetDriveTypeW(&drive) };
    if !matches!(kind, DRIVE_FIXED | DRIVE_REMOVABLE) {
        return false;
    }
    let mut pins = Vec::new();
    if pin_tree(folder, &mut pins).is_err() {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(name) = exe.file_name().filter(|n| {
        n.eq_ignore_ascii_case("diag-ui.exe") || n.eq_ignore_ascii_case("diag-cli.exe")
    }) else {
        return false;
    };
    let (Ok(mut here), Ok(mut previous)) = (
        pin_with_limit(&exe, false, 128 << 20),
        pin_with_limit(&root.join(name), false, 128 << 20),
    ) else {
        return false;
    };
    let (Ok(a), Ok(b)) = (here.metadata(), previous.metadata()) else {
        return false;
    };
    if a.len() != b.len() || !same_image(&mut here, &mut previous, a.len()) {
        return false;
    }
    fs::symlink_metadata(image).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

fn same_image(mut here: impl Read, mut previous: impl Read, mut len: u64) -> bool {
    let mut a = [0; 16 * 1024];
    let mut b = [0; 16 * 1024];
    while len > 0 {
        let n = len.min(a.len() as u64) as usize;
        if here.read_exact(&mut a[..n]).is_err()
            || previous.read_exact(&mut b[..n]).is_err()
            || a[..n] != b[..n]
        {
            return false;
        }
        len -= n as u64;
    }
    true
}

#[cfg(test)]
#[test]
fn stale_owner_check_requires_the_entire_same_binary() {
    let image = vec![5u8; 16 * 1024 + 1];
    let mut other = image.clone();
    let n = image.len() as u64;
    assert!(same_image(&image[..], &other[..], n));
    assert!(!same_image(&image[..], &other[..other.len() - 1], n));
    *other.last_mut().unwrap() = 4;
    assert!(!same_image(&image[..], &other[..], n));
}

fn local_base(exe_dir: &Path) -> Result<PathBuf> {
    let base = fs::canonicalize(exe_dir).map_err(file_error)?;
    let path = base.to_str().ok_or_else(|| failed("Path"))?;
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    if !path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        || path.as_bytes().get(1..3) != Some(br":\")
        || path[3..].contains(':')
    {
        return Err(failed("LocalPathRequired"));
    }
    Ok(PathBuf::from(path))
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    // An installed DLL may open a PnP endpoint without a named SCM service.
    System(PathBuf),
    // Compatibility with an existing, separately managed driver using a
    // verified local DLL. This source never owns the external service.
    Attached,
    Portable,
}

impl Source {
    fn choose(system: Option<PathBuf>, attached: Option<&Path>) -> Self {
        match (system, attached) {
            (Some(dll), _) => Self::System(dll),
            (None, Some(_)) => Self::Attached,
            (None, None) => Self::Portable,
        }
    }
}

pub(super) struct Assets {
    dll: PathBuf,
    managed_driver: Option<PathBuf>,
    source: Source,
    version: &'static str,
    modules: BTreeMap<&'static str, Vec<u8>>,
    unlisted: Vec<PawnioModuleInfo>,
    // Hold path components against rename and PE files against replacement
    // until after the final session handle closes.
    _pins: Vec<File>,
}

impl Assets {
    pub(super) fn discover(exe_dir: &Path, attached: Option<&Path>) -> Result<Self> {
        let source = Source::choose(system::discover()?, attached);
        let local = source == Source::Portable;
        Self::open(exe_dir, source, attached).map_err(|e| match e {
            PawnioStatus::DriverFilesMissing if local => installer::availability(exe_dir),
            PawnioStatus::DriverFilesMissing => failed("MissingAttachedImageOrDll"),
            other => other,
        })
    }

    fn open(exe_dir: &Path, source: Source, attached: Option<&Path>) -> Result<Self> {
        let root = local_base(exe_dir)?.join("drivers").join("pawnio");
        let mut pins = Vec::new();
        let mut dirs = vec![];
        let mut managed_driver = None;
        let (dll, dll_version) = match &source {
            Source::System(dll) => {
                let version = system::verify(dll, &mut pins)?;
                match pin_tree(&root, &mut pins) {
                    Ok(()) => dirs.push(root.clone()),
                    Err(PawnioStatus::DriverFilesMissing) => {}
                    Err(e) => return Err(e),
                }
                let parent = dll.parent().ok_or_else(|| failed("SystemDllPath"))?;
                for name in ["Modules", "PawnIO.Modules"] {
                    let folder = parent.join(name);
                    match pin(&folder, true) {
                        Ok(dir) => {
                            pins.push(dir);
                            dirs.push(folder);
                        }
                        Err(PawnioStatus::DriverFilesMissing) => {}
                        Err(e) => return Err(e),
                    }
                }
                (dll.clone(), version)
            }
            Source::Portable | Source::Attached => {
                pin_tree(&root, &mut pins)?;
                dirs.push(root.clone());
                let dll = root.join("PawnIOLib.dll");
                let (file, digest) = signed(&dll, &[DLL_21, DLL_22], "PawnIOLib.dll")?;
                pins.push(file);
                if source == Source::Portable {
                    managed_driver = Some(root.join("PawnIO.sys"));
                }
                (dll, if digest == DLL_22 { "2.2.0" } else { "2.1.0" })
            }
        };

        // Authenticate the external image whenever SCM identifies one. No
        // local SYS is needed for the system/DLL-only PnP route.
        let version = if let Some(driver) = attached.or(managed_driver.as_deref()) {
            if attached.is_some() {
                pin_tree(
                    driver.parent().ok_or_else(|| failed("ServicePath"))?,
                    &mut pins,
                )?;
            }
            let (file, digest) = signed(driver, &[SYS_21, SYS_22], "PawnIO.sys")?;
            if managed_driver.is_some() && digest == SYS_22 {
                return Err(failed("PnPServiceRequired:2.2.0"));
            }
            pins.push(file);
            if digest == SYS_22 { "2.2.0" } else { "2.1.0" }
        } else {
            dll_version
        };
        let build = crate::readiness::native_x64_build().ok_or_else(|| failed("UnsupportedOS"))?;
        if build < 17763 || (version == "2.1.0" && build < 19041) {
            return Err(failed("UnsupportedOSBuild"));
        }

        let mut assets = Self {
            dll,
            managed_driver,
            source,
            version,
            modules: BTreeMap::new(),
            unlisted: vec![],
            _pins: pins,
        };
        assets.read_modules(&dirs)?;
        Ok(assets)
    }

    fn read_modules(&mut self, dirs: &[PathBuf]) -> Result<()> {
        for (name, expected) in MODULES {
            for dir in dirs {
                let file = match pin(&dir.join(name), false) {
                    Ok(file) => file,
                    Err(PawnioStatus::DriverFilesMissing) => continue,
                    Err(e) => return Err(e),
                };
                let bytes = contents(&file)?;
                let sha256 = hash(&bytes)?;
                if sha256 != expected {
                    self.unlisted.push(PawnioModuleInfo {
                        name: name.into(),
                        sha256,
                        trust: ModuleTrust::CustomModule,
                    });
                }
                self.modules.insert(name, bytes);
                break;
            }
        }
        Ok(())
    }

    pub(super) fn readiness(&self, strict: bool) -> PawnioStatus {
        let missing_modules: Vec<_> = MODULES
            .iter()
            .filter(|(name, _)| !self.modules.contains_key(name))
            .map(|(name, _)| (*name).to_owned())
            .collect();
        let system = self.is_system_dll();
        if !missing_modules.is_empty()
            && (system
                || self.modules.is_empty()
                || required_cpu_module().is_some_and(|name| !self.modules.contains_key(name)))
        {
            return if system {
                PawnioStatus::SystemDriverReadyMissingModules { missing_modules }
            } else {
                PawnioStatus::MissingPortableModules { missing_modules }
            };
        }
        // Replacement is permitted by default. Only the official restricted
        // driver can accept and execute the exact bytes held in memory.
        if strict && !self.unlisted.is_empty() {
            return PawnioStatus::UnlistedModules {
                modules: self.unlisted.clone(),
            };
        }
        let version = self.version.to_owned();
        let modules_loaded = self.modules.len();
        let modules_total = MODULES.len();
        if self.managed_driver.is_none() {
            PawnioStatus::ReadySystem {
                version,
                modules_loaded,
                modules_total,
            }
        } else {
            PawnioStatus::ReadyPortableLocal {
                version,
                modules_loaded,
                modules_total,
            }
        }
    }

    pub(super) fn custom_modules(&self) -> Vec<PawnioModuleInfo> {
        self.unlisted.clone()
    }

    pub(super) fn is_system_dll(&self) -> bool {
        matches!(self.source, Source::System(_))
    }
    pub(super) fn active_system(&self) -> Option<PawnioStatus> {
        self.is_system_dll()
            .then(|| PawnioStatus::ActiveAttachedSystem {
                dll_path: self.dll.clone(),
                detected_version: self.version.into(),
            })
    }
    pub(super) fn dll_path(&self) -> &Path {
        &self.dll
    }
    pub(super) fn managed_driver(&self) -> Option<&Path> {
        self.managed_driver.as_deref()
    }
    pub(super) fn module(&self, name: &str) -> Option<&[u8]> {
        self.modules.get(name).map(Vec::as_slice)
    }
}

#[cfg(target_arch = "x86_64")]
fn required_cpu_module() -> Option<&'static str> {
    let id = std::arch::x86_64::__cpuid(0);
    match [id.ebx, id.edx, id.ecx]
        .map(u32::to_le_bytes)
        .concat()
        .as_slice()
    {
        b"GenuineIntel" => Some("IntelMSR.bin"),
        b"AuthenticAMD" => Some("AMDFamily17.bin"),
        _ => None,
    }
}
#[cfg(not(target_arch = "x86_64"))]
fn required_cpu_module() -> Option<&'static str> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    // Supply only the post-Authenticode result. No test can enter the
    // production loader, use host-specific installation state or call SCM.
    fn inventory(system: Option<PathBuf>, attached: Option<&Path>) -> Assets {
        let source = Source::choose(system, attached);
        let local = Path::new(r"D:\portable\drivers\pawnio");
        let dll = match &source {
            Source::System(dll) => dll.clone(),
            _ => local.join("PawnIOLib.dll"),
        };
        Assets {
            dll,
            managed_driver: (source == Source::Portable).then(|| local.join("PawnIO.sys")),
            version: if source == Source::Portable {
                "2.1.0"
            } else {
                "2.2.0"
            },
            source,
            modules: BTreeMap::new(),
            unlisted: Vec::new(),
            _pins: Vec::new(),
        }
    }

    #[test]
    fn system_pnp_wins_with_or_without_named_service_and_reports_missing_modules() {
        let dll = PathBuf::from(r"C:\Program Files\PawnIO\PawnIOLib.dll");
        for driver in [
            None,
            Some(Path::new(r"C:\Windows\System32\drivers\PawnIO.sys")),
        ] {
            let mut assets = inventory(Some(dll.clone()), driver);
            assert!(assets.managed_driver().is_none());
            assert_eq!(assets.dll_path(), dll);
            assert_eq!(
                assets.readiness(true),
                PawnioStatus::SystemDriverReadyMissingModules {
                    missing_modules: MODULES.map(|(name, _)| name.to_owned()).to_vec()
                }
            );
            assert_eq!(
                assets.active_system(),
                Some(PawnioStatus::ActiveAttachedSystem {
                    dll_path: dll.clone(),
                    detected_version: "2.2.0".into(),
                })
            );
            assets
                .modules
                .extend(MODULES.map(|(name, _)| (name, vec![1])));
            let ready = assets.readiness(true);
            assert!(!ready.is_active());
            assert_eq!(
                ready,
                PawnioStatus::ReadySystem {
                    version: "2.2.0".into(),
                    modules_loaded: 6,
                    modules_total: 6
                }
            );
            assets.modules.remove("LpcIO.bin");
            assert_eq!(
                assets.readiness(true),
                PawnioStatus::SystemDriverReadyMissingModules {
                    missing_modules: vec!["LpcIO.bin".into()],
                }
            );
        }
    }

    #[test]
    fn local_kit_and_system_permit_custom_modules_unless_strict() {
        let mut portable = inventory(None, None);
        assert!(portable.managed_driver().is_some());
        assert!(portable.active_system().is_none());
        let attached = inventory(None, Some(Path::new(r"C:\external\PawnIO.sys")));
        assert!(attached.managed_driver().is_none());
        let dir = std::env::temp_dir().join(format!("pc-diag-pawnio-order-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let local = dir.join("local");
        let system = dir.join("system");
        fs::create_dir(&local).unwrap();
        fs::create_dir(&system).unwrap();
        let mut names = PORTABLE_FILES.to_vec();
        names.extend(["COPYING-PawnIO.txt", "COPYING-Modules.txt"]);
        for name in &names {
            fs::write(local.join(name), b"local").unwrap();
        }
        fs::write(system.join("IntelMSR.bin"), b"system").unwrap();
        portable.read_modules(std::slice::from_ref(&local)).unwrap();
        let reviewed = portable.unlisted.clone();
        assert_eq!(reviewed.len(), 6);
        assert_eq!(reviewed, portable.custom_modules());
        assert!(
            reviewed
                .iter()
                .all(|m| m.trust == ModuleTrust::CustomModule)
        );
        assert!(matches!(
            portable.readiness(true),
            PawnioStatus::UnlistedModules { .. }
        ));
        assert_eq!(
            portable.readiness(false),
            PawnioStatus::ReadyPortableLocal {
                version: "2.1.0".into(),
                modules_loaded: 6,
                modules_total: 6,
            }
        );
        let mut pnp = inventory(Some(system.join("PawnIOLib.dll")), None);
        pnp.read_modules(&[local.clone(), system.clone()]).unwrap();
        assert_eq!(pnp.module("IntelMSR.bin"), Some(b"local".as_slice()));
        assert!(matches!(
            pnp.readiness(false),
            PawnioStatus::ReadySystem { .. }
        ));
        for name in names {
            fs::remove_file(local.join(name)).unwrap();
        }
        let mut changed = inventory(Some(system.join("PawnIOLib.dll")), None);
        for (name, _) in MODULES {
            if name != "IntelMSR.bin" {
                fs::write(local.join(name), b"local").unwrap();
            }
        }
        changed
            .read_modules(&[local.clone(), system.clone()])
            .unwrap();
        assert_eq!(changed.module("IntelMSR.bin"), Some(b"system".as_slice()));
        assert!(matches!(
            changed.readiness(true),
            PawnioStatus::UnlistedModules { .. }
        ));
        for (name, _) in MODULES {
            let root = if name == "IntelMSR.bin" {
                &system
            } else {
                &local
            };
            fs::remove_file(root.join(name)).unwrap();
        }
        fs::remove_dir(local).unwrap();
        fs::remove_dir(system).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn missing_and_substituted_files_never_reach_the_loader() {
        let base =
            std::env::temp_dir().join(format!("pc-diag-sensor-trust-{}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let root = base.join("drivers/pawnio");
        fs::create_dir_all(&root).unwrap();
        assert!(matches!(
            Assets::open(&base, Source::Portable, None),
            Err(PawnioStatus::DriverFilesMissing)
        ));
        fs::write(root.join("PawnIOLib.dll"), b"abc").unwrap();
        assert_eq!(
            hash(b"abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(
            matches!(Assets::open(&base,Source::Portable,None),Err(PawnioStatus::SignatureOrTrustError{reason}) if reason.contains("Unrecognized:PawnIOLib"))
        );
        fs::remove_file(root.join("PawnIOLib.dll")).unwrap();
        fs::remove_dir(&root).unwrap();
        fs::remove_dir(base.join("drivers")).unwrap();
        fs::remove_dir(&base).unwrap();
    }
}
