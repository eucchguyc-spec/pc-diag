//! Resolve running Windows, active page files and configured dump destinations.
//! Read the machine configuration without expanding a caller-controlled environment.
use super::{Disks, invalid, mark, provider, volumes};
use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{
            HKEY_LOCAL_MACHINE, REG_EXPAND_SZ, REG_MULTI_SZ, REG_SZ, RRF_NOEXPAND,
            RRF_RT_REG_DWORD, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_MULTI_SZ, RRF_RT_REG_SZ,
            RegGetValueW,
        },
    },
    core::{PCWSTR, w},
};

const MEMORY: PCWSTR = w!(r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management");
const CRASH: PCWSTR = w!(r"SYSTEM\CurrentControlSet\Control\CrashControl");

fn paths(key: PCWSTR, name: PCWSTR, multi: bool) -> io::Result<Vec<String>> {
    let mut buf = vec![0u16; 65536];
    let mut n = size_of_val(buf.as_slice()) as u32;
    let flags = if multi {
        RRF_RT_REG_MULTI_SZ
    } else {
        RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ
    };
    let mut kind = REG_SZ;
    // SAFETY: only terminated machine registry constants are used. Writable
    // UTF-16 storage is bounded in bytes. Do not expand the process environment.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            name,
            flags | RRF_NOEXPAND,
            Some(&mut kind),
            Some(buf.as_mut_ptr().cast()),
            Some(&mut n),
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(Vec::new());
    }
    if status != ERROR_SUCCESS
        || !n.is_multiple_of(2)
        || (multi && kind != REG_MULTI_SZ)
        || (!multi && !matches!(kind, REG_SZ | REG_EXPAND_SZ))
    {
        return Err(invalid("RMA:UnreadableSystemPath"));
    }
    let data = buf
        .get(..n as usize / 2)
        .filter(|d| d.last() == Some(&0))
        .ok_or_else(|| invalid("RMA:MalformedSystemPath"))?;
    let mut out = Vec::new();
    for text in data.split(|&ch| ch == 0).filter(|part| !part.is_empty()) {
        out.push(String::from_utf16(text).map_err(|_| invalid("RMA:MalformedSystemPath"))?);
    }
    if !multi && out.len() > 1 {
        return Err(invalid("RMA:MalformedSystemPath"));
    }
    Ok(out)
}

fn dump_enabled() -> io::Result<bool> {
    let mut value = 0u32;
    let mut n = size_of::<u32>() as u32;
    // SAFETY: one DWORD output with matching byte length, machine key is read only.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            CRASH,
            w!("CrashDumpEnabled"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut n),
        )
    };
    if status != ERROR_SUCCESS || n != 4 {
        return Err(invalid("RMA:CrashControlUnavailable"));
    }
    Ok(value != 0)
}

fn configured(raw: &str, windows: &str, page: bool) -> io::Result<PathBuf> {
    let mut path = raw.trim();
    if page {
        // PagingFiles may add a pair of sizes after the (possibly quoted) path.
        for _ in 0..2 {
            if let Some((prefix, suffix)) = path.rsplit_once(char::is_whitespace)
                && suffix.parse::<u64>().is_ok()
            {
                path = prefix.trim_end();
            }
        }
    }
    if let Some(quoted) = path.strip_prefix('"') {
        path = quoted
            .strip_suffix('"')
            .ok_or_else(|| invalid("RMA:UnclosedSystemPath"))?;
    }
    let path = path.strip_prefix(r"\??\").unwrap_or(path);
    let mut expanded = path.to_owned();
    for prefix in ["%SystemRoot%", "%windir%", r"\SystemRoot", "%SystemDrive%"] {
        if let Some(head) = path.get(..prefix.len())
            && head.eq_ignore_ascii_case(prefix)
        {
            let suffix = &path[prefix.len()..];
            if !suffix.starts_with('\\') {
                return Err(invalid("RMA:BadSystemPath"));
            }
            let base = if prefix == "%SystemDrive%" {
                windows
                    .get(..2)
                    .ok_or_else(|| invalid("RMA:MissingSystemDrive"))?
            } else {
                windows
            };
            expanded = format!("{base}{suffix}");
            break;
        }
    }
    if expanded.starts_with("Volume{") {
        expanded = format!(r"\\?\{expanded}");
    }
    if expanded.contains(['%', '\0', '"']) || !Path::new(&expanded).is_absolute() {
        return Err(invalid("RMA:UnsupportedSystemPath"));
    }
    Ok(PathBuf::from(expanded))
}

fn existing_parent(mut path: &Path) -> io::Result<&Path> {
    loop {
        match std::fs::symlink_metadata(path) {
            Ok(_) => return Ok(path),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                path = path
                    .parent()
                    .ok_or_else(|| invalid("RMA:MissingSystemPath"))?;
            }
            Err(err) => return Err(err),
        }
    }
}

fn pages(disks: &mut Disks, windows: &str) -> io::Result<()> {
    let mut paths_found: BTreeSet<_> = paths(MEMORY, w!("ExistingPageFiles"), true)?
        .into_iter()
        .collect();
    let runtime = provider::pagefiles();
    if let Ok(active) = runtime.as_ref() {
        paths_found.extend(active.iter().cloned());
    } else if paths_found.is_empty() {
        return Err(invalid("RMA:UnknownActivePageFiles"));
    }
    let active_known = !paths_found.is_empty();
    for p in paths(MEMORY, w!("PagingFiles"), true)? {
        // ?: is Windows' automatic choice, not a volume. Trust only concrete
        // paths from the live page-file inventory for that setting.
        if p.trim_start().starts_with(r"?:\") {
            if !active_known {
                return Err(invalid("RMA:UnknownAutomaticPageFile"));
            }
        } else {
            paths_found.insert(p);
        }
    }
    for raw in paths_found {
        let p = configured(&raw, windows, true)?;
        // The active paging file itself may be exclusively locked by the kernel.
        let dir = p.parent().ok_or_else(|| invalid("RMA:InvalidPagingPath"))?;
        mark(disks, existing_parent(dir)?, |d| d.has_pagefile = true)?;
    }
    Ok(())
}

fn dumps(disks: &mut Disks, windows: &str) -> io::Result<()> {
    let mut destinations = paths(CRASH, w!("DedicatedDumpFile"), false)?;
    destinations.extend(paths(CRASH, w!("DumpFile"), false)?);
    destinations.extend(paths(CRASH, w!("MinidumpDir"), false)?);
    if dump_enabled()? {
        destinations.push(r"%SystemRoot%\MEMORY.DMP".into());
        destinations.push(r"%SystemRoot%\Minidump".into());
    }
    for raw in destinations {
        let p = configured(&raw, windows, false)?;
        mark(disks, existing_parent(&p)?, |d| d.has_crashdump = true)?;
    }
    Ok(())
}

pub(super) fn apply(disks: &mut Disks) -> io::Result<()> {
    let windows = volumes::windows_path()?;
    let mut complete = mark(disks, Path::new(&windows), |d| d.is_boot_disk = true).is_ok();
    let drive = volumes::windows_drive()?;
    complete &= mark(disks, Path::new(&format!("{drive}:\\")), |d| {
        d.is_boot_disk = true
    })
    .is_ok();
    if volumes::logical_mask()? & (1 << 2) != 0 {
        complete &= mark(disks, Path::new(r"C:\"), |d| d.is_system_disk = true).is_ok();
    }
    if let Err(e) = pages(disks, &windows) {
        super::block_all(disks, &format!("Pagefile · {e}"));
    }
    if let Err(e) = dumps(disks, &windows) {
        super::block_all(disks, &format!("Crashdump · {e}"));
    }
    if complete {
        Ok(())
    } else {
        Err(invalid("RMA:IncompleteProtectionEvidence"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn configuration_uses_real_windows_root_and_never_process_environment() {
        let win = r"D:\Windows";
        for (raw, path) in [
            (r"%SYSTEMROOT%\MEMORY.DMP", r"D:\Windows\MEMORY.DMP"),
            (r"\SystemRoot\Minidump", r"D:\Windows\Minidump"),
            (r"%SystemDrive%\dumps\a.bin", r"D:\dumps\a.bin"),
        ] {
            assert_eq!(configured(raw, win, false).unwrap(), Path::new(path));
        }
        assert!(configured(r"%TEMP%\dump.sys", win, false).is_err());
        assert!(configured(r"?:\pagefile.sys", win, true).is_err());
    }
    #[test]
    fn pagefile_sizes_and_nt_paths_do_not_hide_secondary_drives() {
        for raw in [
            r"\??\E:\cache folder\pagefile.sys",
            r#""E:\cache folder\pagefile.sys" 1024 8192"#,
            r"E:\cache folder\pagefile.sys 0 0",
        ] {
            assert_eq!(
                configured(raw, r"D:\Windows", true).unwrap(),
                Path::new(r"E:\cache folder\pagefile.sys")
            );
        }
    }
}
