use super::{bugcheck_name, live_dump_name, parse};
use crate::Evidence;
use chrono::{DateTime, Utc};
use diag_model::MinidumpSummary;
use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const MAX_WER_BYTES: u64 = 4 * 1024 * 1024;

pub(crate) fn collect(
    windows: &Path,
    program_data: &Path,
    since: DateTime<Utc>,
    until: DateTime<Utc>,
    data: &mut Evidence,
) {
    let mut scan = Scan {
        range: since..=until,
        data,
    };
    if let Some(dir) = scan.directory(windows, "Minidump") {
        scan.dumps(dir, false);
    }
    if let Some(dir) = scan.directory(windows, "LiveKernelReports/WATCHDOG") {
        scan.dumps(dir, true);
    }
    collect_wer(program_data, since, until, data);
}

pub(crate) fn collect_wer(
    program_data: &Path,
    since: DateTime<Utc>,
    until: DateTime<Utc>,
    data: &mut Evidence,
) {
    let mut scan = Scan {
        range: since..=until,
        data,
    };
    if let Some(dir) = scan.directory(program_data, "Microsoft/Windows/WER/ReportArchive") {
        scan.reports(&dir);
    }
}

fn is_link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT includes junctions as well as symbolic links.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.is_symlink()
    }
}

fn read_prefix(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn modified_time(meta: &Metadata) -> io::Result<DateTime<Utc>> {
    // File systems can represent timestamps beyond chrono's calendar range.
    let since_epoch = meta
        .modified()?
        .duration_since(UNIX_EPOCH)
        .map_err(|_| io::ErrorKind::InvalidData)?;
    let seconds = i64::try_from(since_epoch.as_secs()).map_err(|_| io::ErrorKind::InvalidData)?;
    DateTime::from_timestamp(seconds, since_epoch.subsec_nanos())
        .filter(parse::usable_time)
        .ok_or(io::ErrorKind::InvalidData.into())
}

struct Scan<'a> {
    range: RangeInclusive<DateTime<Utc>>,
    data: &'a mut Evidence,
}

impl Scan<'_> {
    fn record<T>(&mut self, path: &Path, result: io::Result<T>) -> Option<T> {
        result.inspect_err(|err| self.io_error(path, err)).ok()
    }

    fn io_error(&mut self, path: &Path, err: &io::Error) {
        match err.kind() {
            // Both dump and WER directories can be absent on a healthy host.
            io::ErrorKind::NotFound => {}
            io::ErrorKind::PermissionDenied => {
                self.data
                    .permission_warnings
                    .push(path.display().to_string());
            }
            kind => self.error(path, &format!("{kind:?}")),
        }
    }

    fn error(&mut self, path: &Path, kind: &str) {
        self.data
            .collection_errors
            .push(format!("{}={kind}", path.display()));
    }

    fn directory(&mut self, base: &Path, suffix: &str) -> Option<PathBuf> {
        let mut dir = base.to_path_buf();
        for component in Path::new(suffix) {
            dir.push(component);
            let meta = self.record(&dir, dir.symlink_metadata())?;
            if !meta.is_dir() || is_link(&meta) {
                return None;
            }
        }
        Some(dir)
    }

    fn dumps(&mut self, root: PathBuf, live: bool) {
        let mut pending = vec![root];
        while let Some(dir) = pending.pop() {
            let Some(entries) = self.record(&dir, fs::read_dir(&dir)) else {
                continue;
            };
            for entry in entries {
                let Some(entry) = self.record(&dir, entry) else {
                    continue;
                };
                let path = entry.path();
                let Some(meta) = self.record(&path, entry.metadata()) else {
                    continue;
                };
                if is_link(&meta) {
                    continue;
                }
                if live && meta.is_dir() {
                    pending.push(path);
                } else if meta.is_file()
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("dmp"))
                {
                    self.dump(&path, &meta, live);
                }
            }
        }
    }

    fn dump(&mut self, path: &Path, meta: &Metadata, live: bool) {
        let file_name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let header = match read_prefix(path, parse::DUMP_READ_LIMIT) {
            Ok(bytes) => parse::dump(&bytes),
            // The file was rotated after enumeration. Stale metadata alone
            // could incorrectly turn an unrelated power loss into a BSOD.
            Err(err) if err.kind() == io::ErrorKind::NotFound => return,
            Err(err) => {
                self.io_error(path, &err);
                Err("DumpReadError")
            }
        };
        let (header, parse_error) = match header {
            Ok(header) => (header, None),
            Err(code) => (parse::DumpHeader::default(), Some(code.to_owned())),
        };
        let Some(timestamp_utc) = header
            .time
            .or_else(|| self.record(path, modified_time(meta)))
        else {
            return;
        };
        if !self.range.contains(&timestamp_utc) {
            return;
        }
        let bugcheck_code = match header.code {
            Some(0) | None if live => parse::watchdog_code(&file_name).or(header.code),
            other => other,
        };
        let summary = MinidumpSummary {
            file_name,
            file_path: path.display().to_string(),
            timestamp_utc,
            file_size_bytes: meta.len(),
            bugcheck_code,
            bugcheck_name: bugcheck_code
                .and_then(if live { live_dump_name } else { bugcheck_name })
                .map(str::to_owned),
            params: header.params,
            parse_error,
        };
        if live {
            self.data.live_dumps.push(summary);
        } else {
            self.data.dumps.push(summary);
        }
    }

    fn reports(&mut self, root: &Path) {
        let Some(entries) = self.record(root, fs::read_dir(root)) else {
            return;
        };
        for entry in entries {
            let Some(entry) = self.record(root, entry) else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            let lower = name.to_ascii_lowercase();
            if !lower.contains("livekernelevent") && !lower.contains("bluescreen") {
                continue;
            }
            let dir = entry.path();
            let Some(meta) = self.record(&dir, entry.metadata()) else {
                continue;
            };
            if meta.is_dir() && !is_link(&meta) {
                self.report(&dir.join("Report.wer"), name);
            }
        }
    }

    fn report(&mut self, path: &Path, name: String) {
        let Some(meta) = self.record(path, path.symlink_metadata()) else {
            return;
        };
        if is_link(&meta) || !meta.is_file() {
            return;
        }
        if meta.len() > MAX_WER_BYTES {
            self.error(path, "WerTooLarge");
            return;
        }
        // Keep the bound even if WER appends data after the metadata check.
        let Some(bytes) = self.record(path, read_prefix(path, MAX_WER_BYTES + 1)) else {
            return;
        };
        if bytes.len() as u64 > MAX_WER_BYTES {
            self.error(path, "WerTooLarge");
            return;
        }
        match parse::wer(&bytes, name, || self.record(path, modified_time(&meta))) {
            Ok(mut report) if self.range.contains(&report.timestamp_utc) => {
                report.file_path = path.to_str().map(str::to_owned);
                self.data.wer.push(report);
            }
            Ok(_) => {}
            Err(kind) => self.error(path, kind),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_denied_records_path_and_allows_later_reads() {
        let mut data = Evidence::default();
        let mut scan = Scan {
            range: DateTime::UNIX_EPOCH..=DateTime::UNIX_EPOCH,
            data: &mut data,
        };
        let path = Path::new(r"C:\Windows\Minidump");
        let denied: io::Result<()> = Err(io::ErrorKind::PermissionDenied.into());
        assert_eq!(scan.record(path, denied), None);
        assert_eq!(scan.record(path, Ok(123)), Some(123));
        assert_eq!(data.permission_warnings, [r"C:\Windows\Minidump"]);
        assert!(data.collection_errors.is_empty());
    }

    #[test]
    fn rotated_file_cannot_become_phantom_crash_evidence() -> io::Result<()> {
        let file =
            std::env::current_exe()?.with_file_name(format!("rotated-{}.dmp", std::process::id()));
        let handle = File::create_new(&file)?;
        let meta = handle.metadata()?;
        drop(handle);
        fs::remove_file(&file)?;
        let mut data = Evidence::default();
        let mut scan = Scan {
            range: DateTime::UNIX_EPOCH..=DateTime::<Utc>::MAX_UTC,
            data: &mut data,
        };
        scan.dump(&file, &meta, false);
        assert!(data.dumps.is_empty());
        assert!(data.collection_errors.is_empty());
        Ok(())
    }
}
