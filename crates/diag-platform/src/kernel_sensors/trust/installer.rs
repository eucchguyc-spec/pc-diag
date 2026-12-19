//! The release ships the original interactive installer. The app never
//! extracts drivers from it or supplies switches that change setup behavior.
use super::{Result, failed, hash, local_base, pin_tree, pin_with_limit, verified_signature};
use diag_model::{PAWNIO_INSTALLER_SHA256, PawnioStatus};
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, WAIT_OBJECT_0},
        System::{
            Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
            },
            SystemInformation::GetSystemDirectoryW,
            Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject},
        },
        UI::{
            Shell::{
                SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
                ShellExecuteExW,
            },
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
    core::{HSTRING, Owned, PCWSTR, w},
};

const LIMIT: u64 = 8 << 20;

struct Installer {
    path: PathBuf,
    _pins: Vec<File>,
}

impl Installer {
    fn verify(base: &Path) -> Result<Self> {
        let directory = local_base(base)?.join("redist");
        let mut pins = Vec::new();
        pin_tree(&directory, &mut pins)?;
        let path = directory.join("PawnIO_setup.exe");
        let mut file = pin_with_limit(&path, false, LIMIT)?;
        let mut bytes = Vec::new();
        (&mut file)
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(super::file_error)?;
        if bytes.len() as u64 > LIMIT || hash(&bytes)? != PAWNIO_INSTALLER_SHA256 {
            return Err(failed("InstallerSHA256Mismatch"));
        }
        verified_signature(&path, &file)?;
        pins.push(file);
        Ok(Self { path, _pins: pins })
    }
}

pub(super) fn availability(base: &Path) -> PawnioStatus {
    match Installer::verify(base) {
        Ok(_) => PawnioStatus::BundledInstallerReady,
        Err(PawnioStatus::DriverFilesMissing) => PawnioStatus::MissingPawnIoDriver,
        Err(status) => status,
    }
}

fn verified_launch(base: &Path, launch: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    // Re-open and re-verify at the time of consent. Hold the file against
    // replacement and all ancestors against renames through process exit.
    let setup = Installer::verify(base).map_err(|s| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("PawnIO:Installer:{s:?}"),
        )
    })?;
    launch(&setup.path)
}

/// Invoke only following an explicit click, on a dedicated background thread.
pub fn run_pawnio_installer(exe_dir: &Path) -> io::Result<()> {
    verified_launch(exe_dir, interactive_setup)
}

fn interactive_setup(path: &Path) -> io::Result<()> {
    if cfg!(test) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: balances the successful apartment initialization on this thread.
            unsafe { CoUninitialize() };
        }
    }
    // SAFETY: null reserved pointer. Both S_OK and S_FALSE require a matching uninitialize.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.ok()?;
    let _apartment = Apartment;
    let name = HSTRING::from(path.as_os_str());
    let mut cwd = [0u16; 1024];
    // SAFETY: the supplied buffer is writable and its size is passed in UTF-16 units.
    let n = unsafe { GetSystemDirectoryW(Some(&mut cwd)) } as usize;
    if n == 0 || n >= cwd.len() {
        return Err(io::Error::other("PawnIO:SystemDirectory"));
    }
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(name.as_ptr()),
        lpDirectory: PCWSTR(cwd.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: the fixed verb and both terminated paths are live until
    // return. No shell command string, fallback executable or arguments.
    if let Err(e) = unsafe { ShellExecuteExW(&mut info) } {
        return Err(if e.code() == ERROR_CANCELLED.to_hresult() {
            io::Error::new(io::ErrorKind::Interrupted, "PawnIO:ConsentCancelled")
        } else {
            e.into()
        });
    }
    let raw = info.hProcess;
    if raw.is_invalid() {
        return Err(io::Error::other("PawnIO:NoInstallerProcess"));
    }
    // SAFETY: SEE_MASK_NOCLOSEPROCESS transfers ownership of this new handle.
    let process = unsafe { Owned::new(raw) };
    // SAFETY: the process remains owned for this wait and subsequent exit-code query.
    if unsafe { WaitForSingleObject(*process, INFINITE) } != WAIT_OBJECT_0 {
        return Err(io::Error::last_os_error());
    }
    let mut code = 0;
    // SAFETY: the owned process has exited and code is a writable DWORD.
    unsafe { GetExitCodeProcess(*process, &mut code) }?;
    match code {
        0 => Ok(()),
        1223 | 1602 => Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "PawnIO:SetupCancelled",
        )),
        _ => Err(io::Error::other(format!("PawnIO:SetupExit={code}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tampered_installer_cannot_reach_runas_even_after_a_prior_check() {
        let root = std::env::temp_dir().join(format!("pc-diag-setup-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        assert_eq!(availability(&root), PawnioStatus::MissingPawnIoDriver);
        let dir = root.join("redist");
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("PawnIO_setup.exe");
        std::fs::write(&path, vec![0u8; 3410960]).unwrap();
        assert!(
            matches!(availability(&root), PawnioStatus::SignatureOrTrustError{reason} if reason.contains("SHA256"))
        );
        assert!(verified_launch(&root, |_| panic!("must never start setup")).is_err());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
