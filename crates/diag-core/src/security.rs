//! Explicit elevation via the Windows consent UI. Never mutate a token.
use std::{
    ffi::{OsStr, OsString},
    io,
    os::windows::ffi::OsStrExt,
    path::Path,
};
use windows::{
    Win32::{
        Foundation::HANDLE,
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::{Owned, PCWSTR, w},
};

pub fn is_elevated() -> bool {
    let mut raw = HANDLE::default();
    // SAFETY: current process pseudo-handle, writable out slot, query access only.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) }.is_err() {
        return false;
    }
    // SAFETY: a successful OpenProcessToken transfers ownership to this scope.
    let handle = unsafe { Owned::new(raw) };
    let mut info = TOKEN_ELEVATION::default();
    let mut n = 0;
    let size = size_of::<TOKEN_ELEVATION>() as u32;
    // SAFETY: the exact type and buffer size are passed with an independent count.
    let ok = unsafe {
        GetTokenInformation(
            *handle,
            TokenElevation,
            Some(std::ptr::from_mut(&mut info).cast()),
            size,
            &mut n,
        )
    };
    ok.is_ok() && n == size && info.TokenIsElevated != 0
}

pub fn automated() -> bool {
    cfg!(test)
        || [
            "CI",
            "GITHUB_ACTIONS",
            "TF_BUILD",
            "CARGO_CFG_TEST",
            "RUST_TEST_THREADS",
        ]
        .iter()
        .any(|k| std::env::var_os(k).is_some())
}

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut data: Vec<_> = value.encode_wide().collect();
    if data.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    data.push(0);
    Ok(data)
}

// Win32 argv rules. Double backslashes only before a literal or closing quote.
fn parameters(args: &[OsString]) -> io::Result<Vec<u16>> {
    let mut line = Vec::new();
    for arg in args {
        if !line.is_empty() {
            line.push(32);
        }
        line.push(34);
        let mut slashes = 0;
        for c in arg.encode_wide() {
            if c == 0 {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            if c == 92 {
                slashes += 1;
                continue;
            }
            let count = if c == 34 { slashes * 2 + 1 } else { slashes };
            line.extend(std::iter::repeat_n(92, count));
            slashes = 0;
            line.push(c);
        }
        line.extend(std::iter::repeat_n(92, slashes * 2));
        line.push(34);
    }
    if line.len() > 32766 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    line.push(0);
    Ok(line)
}

fn execute(verb: PCWSTR, path: &Path, args: &[OsString]) -> io::Result<()> {
    let file = wide(path.as_os_str())?;
    let parameters = parameters(args)?;
    let params = if args.is_empty() {
        PCWSTR::null()
    } else {
        PCWSTR(parameters.as_ptr())
    };
    // SAFETY: constant verb, terminated file and optional argument buffers are
    // live through the synchronous call. The returned pseudo-HINSTANCE is a code.
    let result = unsafe {
        ShellExecuteW(
            None,
            verb,
            PCWSTR(file.as_ptr()),
            params,
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    }
    .0 as isize;
    if result > 32 {
        Ok(())
    } else {
        Err(io::Error::other(format!("ShellExecuteW={result}")))
    }
}

pub fn relaunch_elevated(args: &[OsString]) -> io::Result<()> {
    if automated() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "NonInteractive",
        ));
    }
    execute(w!("runas"), &std::env::current_exe()?, args)
}

pub(crate) fn open_dir(path: &Path) -> io::Result<()> {
    if !path.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    execute(w!("open"), path, &[])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quotes_utf16_paths_quotes_and_trailing_slashes() {
        let args = ["", r"D:\儲存 1\", r#"a"b"#, "&|%"].map(OsString::from);
        let data = parameters(&args).unwrap();
        assert_eq!(
            String::from_utf16(&data[..data.len() - 1]).unwrap(),
            r#""" "D:\儲存 1\\" "a\"b" "&|%""#
        );
        assert!(parameters(&[OsString::from("a\0b")]).is_err());
    }
    #[test]
    fn unit_tests_never_launch_consent_ui() {
        assert!(automated());
        assert!(relaunch_elevated(&[]).is_err());
    }
}
