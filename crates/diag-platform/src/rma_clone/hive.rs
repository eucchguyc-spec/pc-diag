//! Mount only the freshly deployed SYSTEM hive, under a fixed temporary name.
//! Never attempt to unload or adopt another process's existing mount.
mod file;
mod keys;
mod privilege;

use diag_model::RmaRegistryPatch;
use std::{
    io,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{ERROR_SUCCESS, WIN32_ERROR},
        System::Registry::{HKEY_LOCAL_MACHINE, RegLoadKeyW, RegUnLoadKeyW},
    },
    core::{HSTRING, PCWSTR, w},
};

const MOUNT: PCWSTR = w!("PC_DIAG_RMA_SYS");
const NAME: &str = r"\REGISTRY\MACHINE\PC_DIAG_RMA_SYS";

fn fail(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn win(label: &str, status: WIN32_ERROR) -> io::Result<()> {
    if status == ERROR_SUCCESS {
        return Ok(());
    }
    let e = io::Error::from_raw_os_error(status.0 as i32);
    Err(io::Error::new(e.kind(), format!("RMA:Hive:{label}:{e}")))
}

fn check(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Acquire) {
        Err(io::Error::new(io::ErrorKind::Interrupted, "RMA:Cancelled"))
    } else {
        Ok(())
    }
}

fn validate(patches: &[RmaRegistryPatch]) -> io::Result<()> {
    if patches.is_empty() || patches.len() > 10 {
        return Err(fail("RMA:Hive:InvalidPatchCount"));
    }
    for (i, p) in patches.iter().enumerate() {
        let permitted = matches!(
            (p.key.as_str(), p.name.as_str(), p.value),
            ("Control", "PortableOperatingSystem", 0 | 1)
                | (
                    r"Services\USBXHCI"
                        | r"Services\USBHUB3"
                        | r"Services\USBSTOR"
                        | r"Services\UASPStor"
                        | r"Services\stornvme"
                        | r"Services\storahci",
                    "Start",
                    0
                )
                | (r"Control\Session Manager\Power", "HiberbootEnabled", 0)
                | (r"Control\BitLocker", "PreventDeviceEncryption", 1)
                | (r"Services\partmgr\Parameters", "SanPolicy", 1 | 4)
        );
        if !permitted
            || patches[..i]
                .iter()
                .any(|a| a.key == p.key && a.name == p.name)
        {
            return Err(fail("RMA:Hive:ForbiddenPatch"));
        }
    }
    Ok(())
}

fn control_sets(current: Option<u32>, default: Option<u32>) -> io::Result<Vec<String>> {
    let mut keys = Vec::new();
    for n in [current, default].into_iter().flatten() {
        if !(1..=999).contains(&n) {
            return Err(fail("RMA:Hive:InvalidControlSet"));
        }
        let name = format!("ControlSet{n:03}");
        if !keys.contains(&name) {
            keys.push(name)
        }
    }
    if keys.is_empty() {
        return Err(fail("RMA:Hive:NoControlSet"));
    }
    Ok(keys)
}

/// Read-only preflight. A denied or linked slot is never considered free.
pub fn available() -> io::Result<()> {
    keys::vacant()
}

// One initial unload and at most three short retries, including unwinding.
// Once an unload succeeds, relinquish ownership before checking the name so
// that a racing new owner can never be unloaded by Drop.
struct Mount<F: FnMut() -> io::Result<()>> {
    unload: F,
    left: u8,
    delay: Duration,
}

impl<F: FnMut() -> io::Result<()>> Mount<F> {
    fn owned(unload: F, delay: Duration) -> Self {
        Self {
            unload,
            left: 4,
            delay,
        }
    }

    fn close(&mut self) -> io::Result<()> {
        while self.left > 0 {
            self.left -= 1;
            match (self.unload)() {
                Ok(()) => {
                    self.left = 0;
                    return Ok(());
                }
                Err(error) if self.left == 0 => return Err(error),
                Err(_) => thread::sleep(self.delay),
            }
        }
        Ok(())
    }
}

impl<F: FnMut() -> io::Result<()>> Drop for Mount<F> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

fn finish(result: io::Result<()>, cleanup: io::Result<()>) -> io::Result<()> {
    match (result, cleanup) {
        (Err(error), Err(other)) => Err(io::Error::new(
            error.kind(),
            format!("{error} / cleanup: {other}"),
        )),
        (Err(e), _) | (_, Err(e)) => Err(e),
        _ => Ok(()),
    }
}

/// Apply the prevalidated plan to the image's own Current and Default sets.
/// The caller must separately authorize and bind the chosen physical target.
pub fn apply(
    windows_root: &Path,
    expected_guid: &str,
    patches: &[RmaRegistryPatch],
    cancel: &AtomicBool,
) -> io::Result<()> {
    check(cancel)?;
    validate(patches)?;
    available()?;
    let pinned = file::HiveFile::open(windows_root, expected_guid)?;
    let path = HSTRING::from(pinned.path.as_os_str());
    let mut privileges = privilege::ThreadPrivileges::enable()?;
    check(cancel)?;
    available()?;
    pinned.verify_mount(windows_root, expected_guid)?;
    // SAFETY: the mount name is fixed; the pinned local non-system volume
    // path cannot be redirected by changing its drive letter during load.
    let loaded = unsafe { RegLoadKeyW(HKEY_LOCAL_MACHINE, MOUNT, &path) };
    win("RegLoadKeyW", loaded)?;
    let mut mount = Mount::owned(
        || {
            // SAFETY: this exact mount was successfully created by us. All keys
            // are scoped to patch() and are released before this runs.
            let result = unsafe { RegUnLoadKeyW(HKEY_LOCAL_MACHINE, MOUNT) };
            win("RegUnLoadKeyW", result)
        },
        Duration::from_millis(100),
    );
    let result = keys::patch(patches, cancel);
    let closed = mount.close().and_then(|()| available());
    let result = finish(result, closed);
    finish(result, privileges.restore())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    #[test]
    fn selection_honors_current_and_next_boot_without_guessing() {
        assert_eq!(
            control_sets(Some(4), Some(2)).unwrap(),
            ["ControlSet004", "ControlSet002"]
        );
        assert_eq!(control_sets(Some(12), Some(12)).unwrap(), ["ControlSet012"]);
        assert_eq!(control_sets(None, Some(3)).unwrap(), ["ControlSet003"]);
        assert!(control_sets(None, None).is_err());
        assert!(control_sets(Some(0), Some(1)).is_err());
        assert!(control_sets(Some(2), Some(1000)).is_err());
    }
    #[test]
    fn allowlist_blocks_aliases_absolute_names_and_unrelated_writes() {
        let patch = RmaRegistryPatch {
            key: r"Services\USBHUB3".into(),
            name: "Start".into(),
            value: 0,
        };
        assert!(validate(std::slice::from_ref(&patch)).is_ok());
        assert!(validate(&[patch.clone(), patch.clone()]).is_err());
        for key in [
            "",
            r"\Registry\Machine\SYSTEM",
            r"HKLM\SYSTEM",
            r"..\Control",
            r"Services\USBSTOR\..",
            r"CurrentControlSet\Services\USBHUB3",
            "Services\\USBHUB3\0",
        ] {
            assert!(
                validate(&[RmaRegistryPatch {
                    key: key.into(),
                    ..patch.clone()
                }])
                .is_err()
            );
        }
        assert!(
            validate(&[RmaRegistryPatch {
                value: 1,
                ..patch.clone()
            }])
            .is_err()
        );
        assert!(
            validate(&[RmaRegistryPatch {
                name: "SymbolicLinkValue".into(),
                ..patch
            }])
            .is_err()
        );
    }
    #[test]
    fn mount_drop_retries_on_cancel_and_midway_failure_but_never_overreaches() {
        for stop in [true, false] {
            let calls = Cell::new(0);
            let failure = || -> io::Result<()> {
                let _guard = Mount::owned(
                    || {
                        calls.set(calls.get() + 1);
                        if calls.get() < 4 {
                            Err(io::Error::other("busy"))
                        } else {
                            Ok(())
                        }
                    },
                    Duration::ZERO,
                );
                check(&AtomicBool::new(stop))?;
                Err(io::Error::other("WriteFailed"))
            };
            assert!(failure().is_err());
            assert_eq!(calls.get(), 4);
        }
        for fail_all in [false, true] {
            let calls = Cell::new(0);
            let mut guard = Mount::owned(
                || {
                    calls.set(calls.get() + 1);
                    if fail_all {
                        Err(io::Error::other("busy"))
                    } else {
                        Ok(())
                    }
                },
                Duration::ZERO,
            );
            assert_eq!(guard.close().is_err(), fail_all);
            drop(guard);
            assert_eq!(calls.get(), if fail_all { 4 } else { 1 });
        }
    }
}
