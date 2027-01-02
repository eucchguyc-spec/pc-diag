//! Never traverse CurrentControlSet, a registry link or an untrusted path.
//! Every lookup is a single component relative to a validated live handle.
use super::{MOUNT, NAME, RmaRegistryPatch, check, control_sets, fail, win};
use std::{io, sync::atomic::AtomicBool};
use windows::{
    Wdk::System::Registry::{KeyNameInformation, NtQueryKey},
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, HANDLE},
        System::Registry::*,
    },
    core::{HSTRING, PCWSTR, w},
};

struct Key {
    handle: HKEY,
    path: String,
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: only successful opens and creations transfer a handle here.
        let _ = unsafe { RegCloseKey(self.handle) };
    }
}

fn name_matches(expected: &str, bytes: u32, units: &[u16]) -> bool {
    if bytes == 0 || !bytes.is_multiple_of(2) {
        return false;
    }
    units
        .get(..(bytes / 2) as usize)
        .and_then(|name| String::from_utf16(name).ok())
        .is_some_and(|name| name.eq_ignore_ascii_case(expected))
}

fn open(
    parent: HKEY,
    part: PCWSTR,
    path: String,
    access: REG_SAM_FLAGS,
) -> io::Result<Option<Key>> {
    let mut handle = HKEY::default();
    // SAFETY: exactly one validated component; OPEN_LINK requests a handle to
    // a symbolic link itself, not its potentially absolute target.
    let rc = unsafe {
        RegOpenKeyExW(
            parent,
            part,
            Some(REG_OPTION_OPEN_LINK.0),
            KEY_QUERY_VALUE | access,
            &mut handle,
        )
    };
    if rc == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    win("RegOpenKeyExW", rc)?;
    let key = Key { handle, path };
    key.verify()?;
    Ok(Some(key))
}

pub(super) fn vacant() -> io::Result<()> {
    if open(HKEY_LOCAL_MACHINE, MOUNT, NAME.to_owned(), KEY_READ)?.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "RMA:Hive:PC_DIAG_RMA_SYS already in use",
        ));
    }
    Ok(())
}

impl Key {
    fn verify(&self) -> io::Result<()> {
        // KEY_NAME_INFORMATION starts with a byte count and a variable UTF-16
        // name. Our fixed paths are short; reject overflow, never truncate.
        #[repr(C)]
        struct Name {
            bytes: u32,
            units: [u16; 512],
        }
        let mut name = Name {
            bytes: 0,
            units: [0; 512],
        };
        let mut used = 0;
        // SAFETY: this is the user-mode ntdll routine. The checked buffer
        // is DWORD-aligned and owned by this synchronous call.
        let status = unsafe {
            NtQueryKey(
                HANDLE(self.handle.0),
                KeyNameInformation,
                Some((&raw mut name).cast()),
                size_of::<Name>() as u32,
                &mut used,
            )
        };
        if status.0 != 0
            || used > size_of::<Name>() as u32
            || used < 4
            || name.bytes > used - 4
            || !name_matches(&self.path, name.bytes, &name.units)
        {
            return Err(fail("RMA:Hive:UnexpectedKeyName"));
        }
        let mut bytes = 0;
        // SAFETY: query only the link value size, no data pointer. Treat a
        // link marker of any type, even a malformed one, as unsafe.
        let rc = unsafe {
            RegQueryValueExW(
                self.handle,
                w!("SymbolicLinkValue"),
                None,
                None,
                None,
                Some(&mut bytes),
            )
        };
        if rc != ERROR_FILE_NOT_FOUND {
            return Err(fail("RMA:Hive:RegistryLinkOrUnreadable"));
        }
        Ok(())
    }

    fn child(&self, part: &str, writable: bool, create: bool) -> io::Result<Key> {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b' ') {
            return Err(fail("RMA:Hive:InvalidKeyComponent"));
        }
        let path = format!(r"{}\{}", self.path, part);
        let name = HSTRING::from(part);
        let access = if writable {
            KEY_QUERY_VALUE | KEY_SET_VALUE
        } else {
            KEY_QUERY_VALUE
        };
        if let Some(key) = open(self.handle, PCWSTR(name.as_ptr()), path.clone(), access)? {
            return Ok(key);
        }
        if !create {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("RMA:Hive:MissingKey:{part}"),
            ));
        }
        self.verify()?;
        let mut handle = HKEY::default();
        let mut disposition = REG_CREATE_KEY_DISPOSITION::default();
        // SAFETY: validated parent and a single allowlisted leaf. Do not
        // silently reopen a key created by a racing process.
        let rc = unsafe {
            RegCreateKeyExW(
                self.handle,
                &name,
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                access,
                None,
                &mut handle,
                Some(&mut disposition),
            )
        };
        win("RegCreateKeyExW", rc)?;
        let k = Key { handle, path };
        if disposition != REG_CREATED_NEW_KEY {
            return Err(fail("RMA:Hive:KeyChanged"));
        }
        k.verify()?;
        Ok(k)
    }

    fn read(&self, name: &str) -> io::Result<Option<u32>> {
        let mut value = 0u32;
        let mut len = size_of::<u32>() as u32;
        // SAFETY: bounded DWORD output, no relative subkey lookup.
        let rc = unsafe {
            RegGetValueW(
                self.handle,
                PCWSTR::null(),
                &HSTRING::from(name),
                RRF_RT_REG_DWORD,
                None,
                Some((&raw mut value).cast()),
                Some(&mut len),
            )
        };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        win("RegGetValueW", rc)?;
        if len != 4 {
            return Err(fail("RMA:Hive:ExpectedDword"));
        }
        Ok(Some(value))
    }

    fn target(&self, relative: &str) -> io::Result<Key> {
        let mut parts = relative.split('\\').peekable();
        let mut current = None;
        let can_create = matches!(
            relative,
            r"Control\BitLocker"
                | r"Control\Session Manager\Power"
                | r"Services\partmgr\Parameters"
        );
        while let Some(part) = parts.next() {
            let last = parts.peek().is_none();
            let parent = current.as_ref().unwrap_or(self);
            current = Some(parent.child(part, last, can_create && last)?);
        }
        current.ok_or_else(|| fail("RMA:Hive:EmptyRelativePath"))
    }

    fn set(&self, patch: &RmaRegistryPatch) -> io::Result<()> {
        self.verify()?;
        if self.read(&patch.name)? == Some(patch.value) {
            return Ok(());
        }
        // SAFETY: target handle and value name have passed the allowlist and
        // native path checks. The kernel copies exactly four bytes.
        let rc = unsafe {
            RegSetValueExW(
                self.handle,
                &HSTRING::from(&patch.name),
                None,
                REG_DWORD,
                Some(&patch.value.to_le_bytes()),
            )
        };
        win("RegSetValueExW", rc)?;
        if self.read(&patch.name)? != Some(patch.value) {
            return Err(fail("RMA:Hive:WriteVerificationFailed"));
        }
        Ok(())
    }
}

pub(super) fn patch(plan: &[RmaRegistryPatch], cancel: &AtomicBool) -> io::Result<()> {
    check(cancel)?;
    let root = open(HKEY_LOCAL_MACHINE, MOUNT, NAME.into(), KEY_QUERY_VALUE)?
        .ok_or_else(|| fail("RMA:Hive:MountMissing"))?;
    let select = root.child("Select", false, false)?;
    let sets = control_sets(select.read("Current")?, select.read("Default")?)?;
    let mut values = Vec::new();
    for name in sets {
        let set = root.child(&name, false, false)?;
        for p in plan {
            check(cancel)?;
            let target = set.target(&p.key)?;
            target.read(&p.name)?;
            values.push((target, p));
        }
    }
    for (target, p) in values {
        check(cancel)?;
        target.set(p)?;
    }
    // SAFETY: the verified hive root is live. Do not flush any host key.
    let rc = unsafe { RegFlushKey(root.handle) };
    win("RegFlushKey", rc)?;
    check(cancel)
}

#[cfg(test)]
#[test]
fn resolved_handle_must_be_under_the_exact_temporary_mount() {
    let expected = format!(r"{NAME}\ControlSet003\Services\stornvme");
    let matches = |s: &str| {
        let units = s.encode_utf16().collect::<Vec<_>>();
        name_matches(&expected, (units.len() * 2) as u32, &units)
    };
    assert!(matches(&expected.to_lowercase()));
    assert!(!matches(
        r"\REGISTRY\MACHINE\SYSTEM\ControlSet003\Services\stornvme"
    ));
    assert!(!matches(&format!(
        r"{NAME}-fake\ControlSet003\Services\stornvme"
    )));
    assert!(!name_matches(&expected, u32::MAX, &[0]));
    assert!(!name_matches(&expected, 10, &[0]));
}
