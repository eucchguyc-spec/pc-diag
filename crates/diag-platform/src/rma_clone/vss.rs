//! One non-persistent VSS backup set. The requestor and its COM apartment
//! stay on the capture thread until DISM finishes reading the shadow.
mod abi;
mod native;

use native::Requestor;
use std::{
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use windows::{
    Win32::Storage::FileSystem::GetVolumeNameForVolumeMountPointW,
    core::{GUID, HSTRING},
};

fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "RMA:Cancelled")
}

fn check(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Acquire) {
        Err(cancelled())
    } else {
        Ok(())
    }
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

pub(super) fn volume_name(letter: char) -> io::Result<String> {
    if !letter.is_ascii_alphabetic() {
        return Err(invalid("RMA:InvalidVolume"));
    }
    let src = HSTRING::from(format!(r"{letter}:\"));
    let mut volume = [0u16; 64];
    // SAFETY: a single drive root and an output slice with SDK-derived capacity.
    unsafe { GetVolumeNameForVolumeMountPointW(&src, &mut volume) }.map_err(io::Error::other)?;
    let n = volume
        .iter()
        .position(|&c| c == 0)
        .ok_or_else(|| invalid("RMA:InvalidVolumeGuid"))?;
    let s = String::from_utf16(&volume[..n]).map_err(io::Error::other)?;
    let valid = s
        .strip_prefix(r"\\?\Volume{")
        .and_then(|s| s.strip_suffix(r"}\"))
        .is_some_and(|s| s.len() == 36 && GUID::try_from(s).is_ok());
    if !valid {
        return Err(invalid("RMA:InvalidVolumeGuid"));
    }
    Ok(s)
}

fn device_root(value: &str) -> io::Result<PathBuf> {
    const PREFIX: &str = r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy";
    let path = value.strip_suffix('\\').unwrap_or(value);
    let suffix = path
        .get(PREFIX.len()..)
        .filter(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()));
    if suffix.is_none()
        || !path
            .get(..PREFIX.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(PREFIX))
    {
        return Err(invalid("RMA:UnexpectedShadowDevice"));
    }
    Ok(PathBuf::from(format!(r"{path}\")))
}

// Preserve the primary failure (including Interrupted) without concealing
// a second error from synchronous cleanup.
fn combine(first: io::Result<()>, second: io::Result<()>) -> io::Result<()> {
    match (first, second) {
        (Err(a), Err(b)) => Err(io::Error::new(a.kind(), format!("{a} / cleanup: {b}"))),
        (Err(e), _) | (_, Err(e)) => Err(e),
        _ => Ok(()),
    }
}

trait Backup {
    fn complete(&mut self) -> io::Result<()>;
    fn abort(&mut self) -> io::Result<()>;
    fn delete(&self, set: GUID) -> io::Result<()>;
}

struct Session<B: Backup> {
    backend: B,
    set: Option<GUID>,
    active: bool,
}

impl<B: Backup> Session<B> {
    fn new(backend: B) -> Self {
        Self {
            backend,
            set: None,
            active: true,
        }
    }
    fn finish(&mut self, success: bool) -> io::Result<()> {
        let mut result = Ok(());
        if self.active {
            if success {
                result = self.backend.complete();
            }
            if !success || result.is_err() {
                result = combine(result, self.backend.abort());
            }
            self.active = false;
        }
        if let Some(set) = self.set {
            let deleted = self.backend.delete(set);
            if deleted.is_ok() {
                self.set = None;
            }
            result = combine(result, deleted);
        }
        result
    }
}

impl<B: Backup> Drop for Session<B> {
    fn drop(&mut self) {
        // Retry a failed deletion once before releasing the auto-release set.
        let _ = self.finish(false);
    }
}

pub struct Snapshot {
    session: Session<Requestor>,
    root: PathBuf,
}

impl Snapshot {
    /// Snapshot only the running C: volume, without exposing a drive or share.
    pub fn create(drive: char, cancel: &AtomicBool) -> io::Result<Self> {
        check(cancel)?;
        if !drive.eq_ignore_ascii_case(&'C') || super::inventory::windows_drive()? != 'C' {
            return Err(invalid("RMA:NotSystemC"));
        }
        let volume = volume_name('C')?;
        let mut session = Session::new(Requestor::initialize()?);
        let creation: io::Result<PathBuf> = (|| {
            session.backend.gather(cancel)?;
            check(cancel)?;
            let set = session.backend.start()?;
            session.set = Some(set);
            let root = session.backend.snapshot(set, &volume, cancel)?;
            check(cancel)?;
            Ok(root)
        })();
        match creation {
            Ok(root) => Ok(Self { session, root }),
            Err(e) => match session.finish(false) {
                Ok(()) => Err(e),
                Err(cleanup) => Err(io::Error::new(
                    e.kind(),
                    format!("{e} / cleanup: {cleanup}"),
                )),
            },
        }
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn cleanup(&mut self) -> io::Result<()> {
        self.session.finish(true)
    }
    pub fn abort(&mut self) -> io::Result<()> {
        self.session.finish(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    #[derive(Default, Clone)]
    struct Mock {
        calls: Rc<RefCell<Vec<&'static str>>>,
        fail_complete: bool,
        fail_first_delete: bool,
    }
    impl Backup for Mock {
        fn complete(&mut self) -> io::Result<()> {
            self.calls.borrow_mut().push("complete");
            if self.fail_complete {
                Err(io::Error::other("WriterError"))
            } else {
                Ok(())
            }
        }
        fn abort(&mut self) -> io::Result<()> {
            self.calls.borrow_mut().push("abort");
            Ok(())
        }
        fn delete(&self, set: GUID) -> io::Result<()> {
            assert_eq!(set, GUID::from_u128(42));
            let mut calls = self.calls.borrow_mut();
            let fail = self.fail_first_delete && !calls.contains(&"delete");
            calls.push("delete");
            if fail {
                Err(io::Error::other("Busy"))
            } else {
                Ok(())
            }
        }
    }

    fn session(mock: &Mock) -> Session<Mock> {
        let mut session = Session::new(mock.clone());
        session.set = Some(GUID::from_u128(42));
        session
    }

    #[test]
    fn failed_capture_and_cancellation_abort_and_remove_exact_set() {
        let mock = Mock::default();
        let capture = || -> io::Result<()> {
            let _guard = session(&mock);
            check(&AtomicBool::new(true))
        };
        assert_eq!(capture().unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(&*mock.calls.borrow(), &["abort", "delete"]);
        mock.calls.borrow_mut().clear();
        drop(Session::new(mock.clone()));
        assert_eq!(&*mock.calls.borrow(), &["abort"]);
    }
    #[test]
    fn completed_once_and_cleanup_retries_failed_deletion_on_drop() {
        let mock = Mock::default();
        let mut s = session(&mock);
        s.finish(true).unwrap();
        s.finish(true).unwrap();
        drop(s);
        assert_eq!(&*mock.calls.borrow(), &["complete", "delete"]);

        let mock = Mock {
            fail_complete: true,
            fail_first_delete: true,
            ..Default::default()
        };
        let mut s = session(&mock);
        let error = s.finish(true).unwrap_err().to_string();
        assert!(error.contains("WriterError") && error.contains("Busy"));
        drop(s);
        assert_eq!(
            &*mock.calls.borrow(),
            &["complete", "abort", "delete", "delete"]
        );
    }

    #[test]
    fn only_vss_device_roots_are_accepted() {
        let input = r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy37";
        assert_eq!(
            device_root(input).unwrap().as_os_str(),
            format!(r"{input}\").as_str()
        );
        for bad in [
            r"C:\",
            r"\\remote\share",
            r"\\?\GLOBALROOT\Device\HarddiskVolume3",
            r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy2\..\Windows",
        ] {
            assert!(device_root(bad).is_err());
        }
    }
}
