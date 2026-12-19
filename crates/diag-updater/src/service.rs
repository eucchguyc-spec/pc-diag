//! Decide ownership by image location. Never infer permission to control an
//! installed service from a name, an image match or a process-wide flag.
#[cfg(windows)]
use std::io;
use std::path::Path;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttachedServiceOverwriteDecision {
    SafeToOverwriteLocalCopy,
    AbortSharedInUse,
}

use AttachedServiceOverwriteDecision::{AbortSharedInUse, SafeToOverwriteLocalCopy};

/// Compare Windows path components even when tests run on a different OS.
/// The SCM adapter resolves SystemRoot via GetSystemWindowsDirectoryW.
/// Reject unknown namespaces and ambiguous DOS paths instead of guessing.
fn components(path: &str) -> Option<Vec<String>> {
    let path = path.trim();
    let path = if let Some(start) = path.strip_prefix('"') {
        start.strip_suffix('"')?
    } else {
        path
    };
    let path = path.replace('/', r"\");
    let path = path
        .strip_prefix(r"\??\")
        .or_else(|| path.strip_prefix(r"\\?\"))
        .unwrap_or(&path);
    if !path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        || path.as_bytes().get(1..3) != Some(br":\")
        || path[3..].contains([':', '"', '%', '<', '>', '|', '?', '*'])
        || path.chars().any(char::is_control)
    {
        return None;
    }
    let mut parts = vec![path[..2].to_ascii_uppercase()];
    for component in path[3..].split('\\') {
        if component.is_empty() || component == "." {
            continue;
        }
        if component == ".." {
            // An NT path with traversal has different treatment under some
            // namespaces. Require an unambiguous absolute path from the SCM.
            return None;
        }
        if component.ends_with([' ', '.']) {
            return None;
        }
        parts.push(component.to_uppercase());
    }
    Some(parts)
}

/// Pure lexical policy. During an install also check canonical paths and
/// file identities with [check_attached_service_path].
pub fn evaluate_attached_service_path(
    service_binary_path: &str,
    exe_dir: &Path,
) -> AttachedServiceOverwriteDecision {
    let Some(mut local) = exe_dir.to_str().and_then(components) else {
        return AbortSharedInUse;
    };
    let Some(service) = components(service_binary_path) else {
        return AbortSharedInUse;
    };
    local.push("DRIVERS".into());
    local.push("PAWNIO".into());
    if service.starts_with(&local) || !service.last().is_some_and(|s| s.ends_with(".SYS")) {
        AbortSharedInUse
    } else {
        SafeToOverwriteLocalCopy
    }
}

/// A different DOS spelling can identify the same binary (short names,
/// junctions, SUBST or hard links). No access, no approval to overwrite.
#[cfg(windows)]
pub fn check_attached_service_path(
    service: &Path,
    exe_dir: &Path,
) -> io::Result<AttachedServiceOverwriteDecision> {
    use std::fs;

    let classify = |path: &Path, base: &Path| {
        evaluate_attached_service_path(path.to_str().unwrap_or_default(), base)
    };
    if classify(service, exe_dir) == AbortSharedInUse {
        return Ok(AbortSharedInUse);
    }
    let real_service = fs::canonicalize(service)?;
    let root = fs::canonicalize(exe_dir)?;
    if classify(&real_service, &root) == AbortSharedInUse {
        return Ok(AbortSharedInUse);
    }
    let local = root.join("drivers").join("pawnio").join("PawnIO.sys");
    if local.try_exists()? && same_file(service, &local)? {
        return Ok(AbortSharedInUse);
    }
    Ok(SafeToOverwriteLocalCopy)
}

#[cfg(windows)]
fn same_file(first: &Path, second: &Path) -> io::Result<bool> {
    Ok(file_id(first)? == file_id(second)?)
}

#[cfg(windows)]
#[doc(hidden)]
pub fn file_id(path: &Path) -> io::Result<(u32, u32, u32)> {
    use std::{
        fs::OpenOptions,
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    };
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
    };
    let file = OpenOptions::new().access_mode(0).open(path)?;
    let mut data = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: borrow the live file handle for this synchronous metadata query.
    // The writable result matches the SDK layout and contains no pointers.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut data) }?;
    Ok((
        data.dwVolumeSerialNumber,
        data.nFileIndexHigh,
        data.nFileIndexLow,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_service_paths_use_component_boundaries() {
        let root = Path::new(r"\\?\D:\Tools\pc diag\");
        for path in [
            r"C:\Program Files\PawnIO\PawnIO.sys",
            r#""\??\C:\Program Files\PawnIO\PawnIO.sys""#,
            r"D:\Tools\pc diag\drivers\PawnIO-alt\PawnIO.sys",
            r"D:\Tools\pc diag-2\drivers\pawnio\PawnIO.sys",
        ] {
            assert_eq!(
                evaluate_attached_service_path(path, root),
                SafeToOverwriteLocalCopy,
                "{path}"
            );
        }
        for path in [
            r"D:\Tools\pc diag\drivers\pawnio\PawnIO.sys",
            r#""d:\TOOLS\PC DIAG\DRIVERS\PAWNIO\PAWNIO.SYS""#,
            r"\??\D:\Tools\pc diag\drivers\pawnio\old\PawnIO.sys",
            r"\\?\D:\Tools\pc diag\drivers\pawnio\PawnIO.sys",
            r"D:/Tools/pc diag//drivers/./pawnio/PawnIO.sys",
            r"D:\Other\..\Tools\pc diag\drivers\pawnio\PawnIO.sys",
            r"\\server\share\PawnIO.sys",
            r"\\?\GLOBALROOT\Device\Disk\bin.sys",
            r"%SomeEnvironmentVariable%\PawnIO.sys",
            r"D:relative\PawnIO.sys",
            r"z:\folder.\PawnIO.sys",
            r#"C:\bin.sys" -x"#,
            "",
            r"Z:\other\driver:stream.sys",
        ] {
            assert_eq!(
                evaluate_attached_service_path(path, root),
                AbortSharedInUse,
                "{path}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn alternate_name_of_the_same_file_cannot_bypass_the_gate() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("portable");
        let driver = root.join(r"drivers\pawnio\PawnIO.sys");
        std::fs::create_dir_all(driver.parent().unwrap())?;
        std::fs::write(&driver, b"offline identity fixture")?;
        let alias = temp.path().join("PawnIO.sys");
        let alternate = std::fs::canonicalize(&driver)?;
        assert!(same_file(&driver, &alternate)?);
        assert_eq!(
            check_attached_service_path(&alternate, &root)?,
            AbortSharedInUse
        );
        assert!(check_attached_service_path(&alias, &root).is_err());
        std::fs::write(&alias, b"external")?;
        assert_eq!(
            check_attached_service_path(&alias, &root)?,
            SafeToOverwriteLocalCopy
        );
        Ok(())
    }
}
