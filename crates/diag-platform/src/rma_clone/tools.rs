//! Native imaging utilities. All arguments are separate OS strings; the
//! partitioning program is constant and only accepts data through its environment.
mod runner;
use runner::{Mode, run};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Read},
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;

pub fn system_dir() -> io::Result<PathBuf> {
    let mut buf = [0u16; 32768];
    // SAFETY: Windows receives the actual writable slice and its length.
    let count = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    if count == 0 || count >= buf.len() {
        return Err(io::Error::other("RMA:System32"));
    }
    Ok(PathBuf::from(OsString::from_wide(&buf[..count])))
}

#[derive(Debug, PartialEq)]
pub enum DismLine {
    Progress(f32),
    Error(String),
    Log,
}
pub fn parse_dism_progress(line: &str) -> DismLine {
    let lower = line.trim().to_lowercase();
    if ["error:", "error ", "錯誤", "错误", "failed:", "failure:"]
        .iter()
        .any(|k| lower.starts_with(k))
    {
        return DismLine::Error(line.trim().into());
    }
    if let Some(pos) = lower.find(['%', '％']) {
        let value: String = lower[..pos]
            .trim_end()
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '-'))
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if let Ok(v) = value.replace(',', ".").parse::<f32>()
            && (0.0..=100.).contains(&v)
        {
            return DismLine::Progress(v);
        }
    }
    DismLine::Log
}

fn read_output(mut pipe: impl Read, mut emit: impl FnMut(String)) -> io::Result<()> {
    let mut buf = [0u8; 4096];
    let mut line = Vec::with_capacity(400);
    let mut send = |line: &mut Vec<u8>| {
        if !line.is_empty() {
            let s = String::from_utf8_lossy(line)
                .trim()
                .replace(char::is_control, " ");
            if !s.is_empty() {
                emit(s);
            }
            line.clear()
        }
    };
    loop {
        let n = pipe.read(&mut buf)?;
        if n == 0 {
            send(&mut line);
            return Ok(());
        }
        for &b in &buf[..n] {
            if b == 0 {
                continue;
            }
            if matches!(b, b'\r' | b'\n') || line.len() == 8192 {
                send(&mut line)
            } else {
                line.push(b)
            }
        }
    }
}

pub fn check_cancel(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Acquire) {
        Err(io::Error::new(io::ErrorKind::Interrupted, "RMA:Cancelled"))
    } else {
        Ok(())
    }
}

pub fn named_arg(key: &str, path: &Path) -> OsString {
    let mut arg = OsString::from(key);
    arg.push(path);
    arg
}
fn dism(work: Option<(&Path, &str)>) -> io::Result<Command> {
    let mut cmd = Command::new(system_dir()?.join("dism.exe"));
    cmd.arg("/English");
    if let Some((dir, phase)) = work {
        // DISM may clear its scratch directory. Never put the source link,
        // log, exclusions or image itself inside that disposable directory.
        let empty = dir.join(phase);
        std::fs::create_dir(&empty)?;
        cmd.arg(named_arg("/ScratchDir:", &empty))
            .arg(named_arg("/LogPath:", &dir.join("dism.log")));
    } else {
        // Query only. Do not create a log beside the source or the destination.
        cmd.arg("/LogPath:NUL");
    }
    Ok(cmd)
}

fn decimal(n: &str) -> Option<u64> {
    if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse().ok()
}
fn number(raw: &str) -> Option<u64> {
    let n = raw
        .trim()
        .strip_suffix("bytes")
        .or_else(|| raw.trim().strip_suffix("Bytes"))?
        .trim();
    if !n.contains([',', ' ', '\u{a0}']) {
        return decimal(n);
    }
    let mut groups = n.split([',', ' ', '\u{a0}']);
    let first = groups.next()?;
    if first.len() > 3 {
        return None;
    }
    let mut total = decimal(first)?;
    for part in groups {
        if part.len() != 3 {
            return None;
        }
        total = total.checked_mul(1000)?.checked_add(decimal(part)?)?;
    }
    Some(total)
}
#[derive(Default)]
struct WimInfo {
    index: Option<u64>,
    bytes: Option<u64>,
    invalid: bool,
}
impl WimInfo {
    fn line(&mut self, s: &str) {
        let Some((key, value)) = s.split_once(':') else {
            return;
        };
        let (dest, n) = match key.trim() {
            "Index" => (&mut self.index, decimal(value.trim())),
            "Size" => (&mut self.bytes, number(value)),
            _ => return,
        };
        self.invalid |= dest.is_some() || n.is_none();
        *dest = n;
    }
    fn finish(self, index: u32) -> io::Result<u64> {
        if self.invalid || index == 0 || self.index != Some(index.into()) {
            return Err(io::Error::other("RMA:WimIndexOrMetadataInvalid"));
        }
        self.bytes
            .filter(|n| *n > 0)
            .ok_or_else(|| io::Error::other("RMA:UnknownWimSize"))
    }
}
pub fn wim_info(path: &Path, index: u32, cancel: &AtomicBool) -> io::Result<u64> {
    let mut cmd = dism(None)?;
    cmd.arg("/Get-WimInfo")
        .arg(named_arg("/WimFile:", path))
        .arg(format!("/Index:{index}"));
    let mut info = WimInfo::default();
    run(cmd, cancel, Mode::Interruptible, |s| info.line(s))?;
    info.finish(index)
}

/// Validate files in an existing WIM before committing any target changes.
pub fn check_wim_contents(path: &Path, index: u32, cancel: &AtomicBool) -> io::Result<()> {
    let mut cmd = dism(None)?;
    cmd.arg("/List-Image")
        .arg(named_arg("/ImageFile:", path))
        .arg(format!("/Index:{index}"));
    let mut kernel = false;
    let mut hive = false;
    run(cmd, cancel, Mode::Interruptible, |line| {
        let path = line.trim().trim_start_matches('\\');
        kernel |= path.eq_ignore_ascii_case(r"Windows\System32\ntoskrnl.exe");
        hive |= path.eq_ignore_ascii_case(r"Windows\System32\config\SYSTEM");
    })?;
    if !kernel || !hive {
        return Err(io::Error::other(
            "RMA:映像缺少可核對的 Windows 核心或 SYSTEM Hive",
        ));
    }
    Ok(())
}

pub fn capture(
    root: &Path,
    wim: &Path,
    work: &Path,
    cancel: &AtomicBool,
    line: impl FnMut(&str),
) -> io::Result<()> {
    let ini = work.join("WimScript.ini");
    let mut config = String::from("[ExclusionList]\r\n");
    for key in super::files::capture_exclusions(root, cancel)? {
        config.push_str(&format!("\\{key}\r\n"));
    }
    std::fs::write(&ini, config)?;
    let mut cmd = dism(Some((work, "capture-temp")))?;
    cmd.arg("/Capture-Image")
        .arg(named_arg("/ImageFile:", wim))
        .arg(named_arg("/CaptureDir:", root))
        .arg("/Name:PC-Diag Windows")
        .arg("/Compress:fast")
        .arg("/CheckIntegrity")
        .arg("/Verify")
        .arg("/EA")
        .arg(named_arg("/ConfigFile:", &ini));
    run(cmd, cancel, Mode::Interruptible, line)
}

fn letter(letter: char) -> io::Result<String> {
    if !('D'..='Z').contains(&letter) {
        return Err(io::Error::other("RMA:InvalidDriveLetter"));
    }
    Ok(format!("{letter}:"))
}
pub fn apply(
    wim: &Path,
    index: u32,
    win: char,
    work: &Path,
    cancel: &AtomicBool,
    line: impl FnMut(&str),
) -> io::Result<()> {
    let mut cmd = dism(Some((work, "apply-temp")))?;
    cmd.arg("/Apply-Image")
        .arg(named_arg("/ImageFile:", wim))
        .arg(format!("/Index:{index}"))
        .arg(format!("/ApplyDir:{}\\", letter(win)?))
        .arg("/Verify")
        .arg("/CheckIntegrity")
        .arg("/EA");
    run(cmd, cancel, Mode::Interruptible, line)
}
fn boot_args(efi: char, win: char) -> io::Result<[String; 5]> {
    if efi == win {
        return Err(io::Error::other("RMA:BootTargetCollision"));
    }
    Ok([
        format!(r"{}\Windows", letter(win)?),
        "/s".into(),
        letter(efi)?,
        "/f".into(),
        "UEFI".into(),
    ])
}
pub fn boot(efi: char, win: char, cancel: &AtomicBool, line: impl FnMut(&str)) -> io::Result<()> {
    let mut cmd = Command::new(system_dir()?.join("bcdboot.exe"));
    cmd.args(boot_args(efi, win)?);
    run(cmd, cancel, Mode::Atomic, line)
}

pub fn storage_program() -> io::Result<Command> {
    let sys = system_dir()?;
    let mut cmd = Command::new(sys.join(r"WindowsPowerShell\v1.0\powershell.exe"));
    cmd.env("PSModulePath", sys.join(r"WindowsPowerShell\v1.0\Modules"))
        .env("RMA_SYSTEM32", &sys)
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"]);
    Ok(cmd)
}
/// The program text is embedded at build time, never sourced from a user file.
pub fn run_storage(
    cmd: Command,
    cancel: &AtomicBool,
    mut revalidate: impl FnMut() -> io::Result<()>,
    line: impl FnMut(&str),
) -> io::Result<()> {
    run(cmd, cancel, Mode::Awaiting(&mut revalidate), line)
}

pub fn check_programs(for_target: bool) -> io::Result<()> {
    let sys = system_dir()?;
    for name in [
        "dism.exe",
        "bcdboot.exe",
        "mountvol.exe",
        r"WindowsPowerShell\v1.0\powershell.exe",
        r"WindowsPowerShell\v1.0\Modules\Storage\Storage.psd1",
    ] {
        if !for_target && name != "dism.exe" {
            continue;
        }
        if !sys.join(OsStr::new(name)).is_file() {
            return Err(io::Error::other(format!("RMA:缺少 {name}")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn index_size_and_metadata_must_be_unambiguous() {
        for extra in [
            "Index : 2",
            "Size : 1 bytes",
            "Size : 1,2 bytes",
            "Index : 1",
        ] {
            let mut info = WimInfo::default();
            for row in ["Index : 1", "Size : 8,123,456 bytes", extra] {
                info.line(row)
            }
            assert!(info.finish(1).is_err());
        }
        let mut good = WimInfo::default();
        good.line("Index : 4");
        good.line("Size : 8,123,456 bytes");
        assert_eq!(good.finish(4).unwrap(), 8123456);
        assert!(number("1,23 bytes").is_none());
    }
    #[test]
    fn progress_and_errors_are_not_confused() {
        for (s, pct) in [
            ("[=== 11.3% ]", 11.3),
            ("進度：100％", 100.),
            ("Progress: 43,5 %", 43.5),
        ] {
            assert_eq!(parse_dism_progress(s), DismLine::Progress(pct))
        }
        for s in ["Error: 87", "錯誤: 0x80070005", "错误: 100%"] {
            assert!(matches!(parse_dism_progress(s), DismLine::Error(_)))
        }
        assert_eq!(parse_dism_progress("a 500%"), DismLine::Log);
        assert_eq!(number(" 10,002,480 bytes"), Some(10002480));
        assert_eq!(number("-4000 bytes"), None);
    }
    #[test]
    fn streams_cr_progress_and_preserves_single_argv_paths() {
        let mut rows = Vec::new();
        read_output(&b"1%\r2%\r\nDone"[..], |s| rows.push(s)).unwrap();
        assert_eq!(rows, ["1%", "2%", "Done"]);
        let path = Path::new(r"D:\Images A & B\install.wim");
        assert_eq!(
            named_arg("/ImageFile:", path),
            OsStr::new(r"/ImageFile:D:\Images A & B\install.wim")
        );
    }
    #[test]
    fn bcd_always_targets_a_separate_explicit_esp() {
        assert_eq!(
            boot_args('Q', 'P').unwrap(),
            [r"P:\Windows", "/s", "Q:", "/f", "UEFI"]
        );
        for bad in ['P', 'C', '1', ';', '\0'] {
            assert!(boot_args(bad, 'P').is_err())
        }
    }
}
