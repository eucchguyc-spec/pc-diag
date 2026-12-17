//! Verify the official x64 release before the first DLL or SCM load.
//! The module signature format is PawnIO-specific. Pin the exact signed
//! release bytes here, then require acceptance by the signed driver as well.
use diag_model::PawnioStatus;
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
const MODULES: [(&str, &str); 6] = [
    (
        "IntelMSR.bin",
        "30a5a302283de1e080dfee99e686eca91d7e53e911095cb91a320fb961f1ce12",
    ),
    (
        "AMDFamily17.bin",
        "dae74615761b78bdf064dfb3e136252ddcc6fc727d88f14738d0e5800d427a91",
    ),
    (
        "RyzenSMU.bin",
        "301d9ca397108e09f31bfbd5ac4c9bb4f352a5de68532c32db3ba7ddcde93450",
    ),
    (
        "LpcIO.bin",
        "b3896a1cab0d808fca31fe2ebcae045d59dac690da87b17c858bb8da357eb45e",
    ),
    (
        "SmbusI801.bin",
        "a0f7d066e7efda28c0e754c1f52dbd8dc280d388ba8575b514a80cb67490530c",
    ),
    (
        "SmbusPIIX4.bin",
        "91f9b4b1c39e3d399ce48477a89d8f6bd3e58a2241064a4daec3a1513dff56e5",
    ),
];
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
    let assets = Assets::open(exe_dir, None)?;
    if assets.modules.len() != MODULES.len() {
        return Err(PawnioStatus::DriverFilesMissing);
    }
    Ok(())
}

fn failed(why: &str) -> PawnioStatus {
    PawnioStatus::LoadFailed {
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
            !meta.is_file() || meta.len() == 0 || meta.len() > 2 << 20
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

pub(super) struct Assets {
    dll: PathBuf,
    driver: PathBuf,
    modules: BTreeMap<&'static str, Vec<u8>>,
    // Hold path components against rename and PE files against replacement
    // until after the final session handle closes.
    _pins: Vec<File>,
}
impl Assets {
    pub(super) fn open(exe_dir: &Path, attached_driver: Option<&Path>) -> Result<Self> {
        let base = fs::canonicalize(exe_dir).map_err(file_error)?;
        let path = base.to_str().ok_or_else(|| failed("Path"))?;
        let path = path.strip_prefix(r"\\?\").unwrap_or(path);
        if !path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            || path.as_bytes().get(1..3) != Some(br":\")
            || path[3..].contains(':')
        {
            return Err(failed("LocalPathRequired"));
        }
        let base = Path::new(path);
        let root = base.join("drivers").join("pawnio");
        let mut pins = Vec::new();
        for dir in root
            .ancestors()
            .filter(|d| d.parent().is_some())
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            pins.push(pin(dir, true)?);
        }
        let dll = root.join("PawnIOLib.dll");
        let driver = attached_driver
            .map(Path::to_owned)
            .unwrap_or_else(|| root.join("PawnIO.sys"));
        let (dll_file, _) = signed(&dll, &[DLL_21, DLL_22], "PawnIOLib.dll")?;
        let (sys_file, version) = signed(&driver, &[SYS_21, SYS_22], "PawnIO.sys")?;
        if attached_driver.is_none() && version == SYS_22 {
            // 2.2 creates the endpoint in AddDevice. A legacy SCM start
            // alone cannot supply a PnP device node and must not claim success.
            return Err(failed("PnPServiceRequired:2.2.0"));
        }
        let build = crate::readiness::native_x64_build().ok_or_else(|| failed("UnsupportedOS"))?;
        if build < 17763 || (version == SYS_21 && build < 19041) {
            return Err(failed("UnsupportedOSBuild"));
        }
        pins.extend([dll_file, sys_file]);
        let mut modules = BTreeMap::new();
        for (name, expected) in MODULES {
            let file = match pin(&root.join(name), false) {
                Ok(f) => f,
                Err(PawnioStatus::DriverFilesMissing) => continue,
                Err(e) => return Err(e),
            };
            let bytes = contents(&file)?;
            if hash(&bytes)? != expected {
                return Err(failed(&format!("Unrecognized:{name}")));
            }
            modules.insert(name, bytes);
        }
        if modules.is_empty()
            || required_cpu_module().is_some_and(|name| !modules.contains_key(name))
        {
            return Err(PawnioStatus::DriverFilesMissing);
        }
        Ok(Self {
            dll,
            driver,
            modules,
            _pins: pins,
        })
    }
    pub(super) fn dll_path(&self) -> &Path {
        &self.dll
    }
    pub(super) fn driver_path(&self) -> &Path {
        &self.driver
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
    #[test]
    fn missing_and_substituted_files_never_reach_the_loader() {
        let base =
            std::env::temp_dir().join(format!("pc-diag-sensor-trust-{}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let root = base.join("drivers/pawnio");
        fs::create_dir_all(&root).unwrap();
        assert!(matches!(
            Assets::open(&base, None),
            Err(PawnioStatus::DriverFilesMissing)
        ));
        fs::write(root.join("PawnIOLib.dll"), b"abc").unwrap();
        assert_eq!(
            hash(b"abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(
            matches!(Assets::open(&base,None),Err(PawnioStatus::LoadFailed{reason}) if reason.contains("Unrecognized:PawnIOLib"))
        );
        fs::remove_file(root.join("PawnIOLib.dll")).unwrap();
        fs::remove_dir(&root).unwrap();
        fs::remove_dir(base.join("drivers")).unwrap();
        fs::remove_dir(&base).unwrap();
    }
}
