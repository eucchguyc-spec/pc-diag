//! I/O initiated by a desktop action always runs off the drawing thread.
use crate::{DiagController, DiagEvent, SurfaceMap, TaskHandle};
use diag_model::{DriveStorageReport, SCHEMA_VERSION, SessionReport, SystemSnapshot};
use std::{
    ffi::OsString,
    fs,
    io::{self, Read},
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};
use windows::{
    Win32::{System::Diagnostics::ToolHelp::*, UI::Controls::Dialogs::*},
    core::{Owned, PCWSTR, PWSTR},
};

#[derive(Debug, Clone)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
}
#[derive(Clone, Copy)]
pub enum FileKind {
    Snapshot(usize),
    Scan,
    MemtestXml,
}
#[derive(Clone, Copy)]
pub enum Export {
    Json,
    Markdown,
}

// Freeze only references on the drawing thread. Comparing and attaching live
// values, including a possible full snapshot clone, belongs to the export job.
struct Supplements {
    devices: Option<Arc<diag_model::DevicesDriversReport>>,
    tree: Option<Arc<diag_model::UnifiedSensorTreeReport>>,
    kernel: Option<diag_model::KernelSensorSnapshot>,
    status: diag_model::PawnioStatus,
}
impl Supplements {
    fn attach(self, snapshot: &mut Arc<SystemSnapshot>) {
        if let Some(devices) = self.devices
            && snapshot.devices_drivers.as_ref() != Some(devices.as_ref())
        {
            Arc::make_mut(snapshot).devices_drivers = Some(Arc::unwrap_or_clone(devices));
        }
        let kernel = self
            .kernel
            .filter(|k| k.status == self.status && k.status.is_active());
        if snapshot.kernel_sensors != kernel {
            Arc::make_mut(snapshot).kernel_sensors = kernel;
        }
        if let Some(mut tree) = self.tree {
            if tree.pawnio_status != self.status {
                Arc::make_mut(&mut tree).invalidate_kernel(self.status);
            }
            if snapshot.sensor_tree.as_ref() != Some(tree.as_ref()) {
                Arc::make_mut(snapshot).sensor_tree = Some(Arc::unwrap_or_clone(tree));
            }
        } else if snapshot
            .sensor_tree
            .as_ref()
            .is_some_and(|t| t.pawnio_status != self.status)
            && let Some(t) = Arc::make_mut(snapshot).sensor_tree.as_mut()
        {
            t.invalidate_kernel(self.status);
        }
    }
}

fn processes() -> io::Result<Vec<ProcessInfo>> {
    // SAFETY: snapshot owns the process-list data. No process is opened.
    let raw =
        unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.map_err(io::Error::other)?;
    // SAFETY: the handle is newly acquired and uniquely owned here.
    let handle = unsafe { Owned::new(raw) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut list = Vec::new();
    // SAFETY: the output is correctly sized and handle remains live.
    unsafe { Process32FirstW(*handle, &mut entry) }.map_err(io::Error::other)?;
    loop {
        let pid = entry.th32ProcessID;
        if pid > 4 && pid != std::process::id() {
            let end = entry
                .szExeFile
                .iter()
                .position(|&x| x == 0)
                .unwrap_or(entry.szExeFile.len());
            list.push(ProcessInfo {
                pid,
                name: String::from_utf16_lossy(&entry.szExeFile[..end]),
            });
        }
        // SAFETY: subsequent entries use the same initialized buffer.
        if unsafe { Process32NextW(*handle, &mut entry) }.is_err() {
            break;
        }
    }
    list.sort_by_cached_key(|p| (p.name.to_lowercase(), p.pid));
    Ok(list)
}

pub(crate) fn pick(kind: FileKind) -> io::Result<Option<PathBuf>> {
    match kind {
        FileKind::Snapshot(_) => pick_file("JSON", "json"),
        FileKind::Scan => pick_file("pc-diag", "bin"),
        FileKind::MemtestXml => pick_file("MemTest86 XML", "xml"),
    }
}

pub fn pick_pawnio_zip() -> io::Result<Option<PathBuf>> {
    pick_file("PawnIO.Modules", "zip")
}

fn pick_file(label: &str, ext: &str) -> io::Result<Option<PathBuf>> {
    let filter: Vec<u16> = format!("{label} (*.{ext})\0*.{ext}\0\0")
        .encode_utf16()
        .collect();
    let mut name = vec![0u16; 32768];
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(name.as_mut_ptr()),
        nMaxFile: name.len() as u32,
        Flags: OFN_EXPLORER
            | OFN_DONTADDTORECENT
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_NODEREFERENCELINKS,
        ..Default::default()
    };
    // SAFETY: double-NUL filter, writable path buffer sized in WCHARs and
    // correct structure size. The synchronous dialog retains no pointers.
    if !unsafe { GetOpenFileNameW(&mut ofn) }.as_bool() {
        // SAFETY: queried immediately on the same dialog thread.
        let code = unsafe { CommDlgExtendedError() }.0;
        if code != 0 {
            return Err(io::Error::other(format!("OpenDialog=0x{code:X}")));
        }
        return Ok(None);
    }
    let end = name
        .iter()
        .position(|&c| c == 0)
        .ok_or(io::ErrorKind::InvalidData)?;
    let path = PathBuf::from(OsString::from_wide(&name[..end]));
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        || !path.symlink_metadata()?.is_file()
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(Some(path))
}

const SNAPSHOT_LIMIT: u64 = 128 * 1024 * 1024;

fn read_capture(mut input: impl Read, cancel: &AtomicBool) -> io::Result<Option<Vec<u8>>> {
    // Cancellation during an active read takes effect between chunks. Do not
    // use ErrorKind::Interrupted in Read::read; read_to_end would retry it.
    let mut bytes = Vec::new();
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(None);
        }
        let size = (SNAPSHOT_LIMIT + 1 - bytes.len() as u64).min(256 * 1024);
        let n = input.by_ref().take(size).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > SNAPSHOT_LIMIT {
            return Err(io::Error::other("Snapshot:SizeOrType"));
        }
        if (n as u64) < size {
            return Ok((!cancel.load(Ordering::Acquire)).then_some(bytes));
        }
    }
}

fn read_snapshot(path: &Path, cancel: &AtomicBool) -> io::Result<Option<SystemSnapshot>> {
    if cancel.load(Ordering::Acquire) {
        return Ok(None);
    }
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() > SNAPSHOT_LIMIT {
        return Err(io::Error::other("Snapshot:SizeOrType"));
    }
    let Some(bytes) = read_capture(fs::File::open(path)?, cancel)? else {
        return Ok(None);
    };
    let snap: SystemSnapshot = if let Some(raw) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let (words, tail) = raw.as_chunks::<2>();
        if !tail.is_empty() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let text = char::decode_utf16(words.iter().copied().map(u16::from_le_bytes))
            .collect::<Result<String, _>>()
            .map_err(io::Error::other)?;
        drop(bytes);
        if cancel.load(Ordering::Acquire) {
            return Ok(None);
        }
        serde_json::from_str(&text)?
    } else {
        serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))?
    };
    if snap.schema_version != SCHEMA_VERSION {
        return Err(io::Error::other(format!("Schema={}", snap.schema_version)));
    }
    Ok((!cancel.load(Ordering::Acquire)).then_some(snap))
}

impl DiagController {
    pub fn list_windows(&self) -> io::Result<TaskHandle> {
        TaskHandle::start("diag-visible-windows", |_, _| {
            Ok(DiagEvent::Windows(diag_session::enumerate_visible_windows()))
        })
    }

    pub fn list_processes(&self) -> io::Result<TaskHandle> {
        TaskHandle::start("diag-processes", |_, _| {
            Ok(DiagEvent::Processes(processes()?))
        })
    }
    pub fn list_snapshots(&self) -> io::Result<TaskHandle> {
        let paths = self.paths.clone();
        TaskHandle::start("diag-files", move |cancel, _| {
            let mut files = Vec::new();
            for folder in [paths.snapshots(), paths.sessions()] {
                let entries = match fs::read_dir(folder) {
                    Ok(v) => v,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    Err(e) => return Err(e),
                };
                for entry in entries {
                    if cancel.load(Ordering::Acquire) {
                        return Ok(DiagEvent::Done);
                    }
                    let entry = entry?;
                    let path = entry.path();
                    if !path
                        .extension()
                        .is_some_and(|s| s.eq_ignore_ascii_case("json"))
                    {
                        continue;
                    }
                    let meta = match entry.metadata() {
                        Ok(meta) => meta,
                        // A file removed during enumeration should not hide the
                        // remaining snapshots and recordings.
                        Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                        Err(e) => return Err(e),
                    };
                    if meta.is_file() {
                        files.push((meta.modified().ok(), path));
                    }
                }
            }
            // Mix snapshots and sessions by recency, not by the differing
            // "snapshot-" and "session-" filename prefixes.
            files.sort_unstable_by(|a, b| b.cmp(a));
            Ok(DiagEvent::Files(
                files.into_iter().map(|(_, path)| path).collect(),
            ))
        })
    }
    pub fn choose(
        &self,
        kind: FileKind,
        snapshot: Option<Arc<SystemSnapshot>>,
    ) -> io::Result<TaskHandle> {
        let ram = self.ram.clone();
        TaskHandle::start("diag-choose", move |cancel, _| {
            if cancel.load(Ordering::Acquire) {
                return Ok(DiagEvent::Done);
            }
            let Some(path) = pick(kind)? else {
                return Ok(DiagEvent::Done);
            };
            if cancel.load(Ordering::Acquire) {
                return Ok(DiagEvent::Done);
            }
            match kind {
                FileKind::MemtestXml => ram.import(&path),
                FileKind::Snapshot(index) => Ok(DiagEvent::Picked(index, path)),
                FileKind::Scan => {
                    let drives = snapshot
                        .as_ref()
                        .and_then(|s| s.storage.as_deref())
                        .unwrap_or_default();
                    Ok(DiagEvent::Surface(Arc::new(SurfaceMap::open(
                        &path, drives,
                    )?)))
                }
            }
        })
    }
    pub fn compare(&self, old: PathBuf, new: PathBuf) -> io::Result<TaskHandle> {
        TaskHandle::start("diag-diff", move |cancel, _| {
            let Some(a) = read_snapshot(&old, cancel)? else {
                return Ok(DiagEvent::Done);
            };
            let b = if old == new {
                None
            } else {
                let Some(b) = read_snapshot(&new, cancel)? else {
                    return Ok(DiagEvent::Done);
                };
                Some(b)
            };
            let diff = crate::diff_snapshots(&a, b.as_ref().unwrap_or(&a));
            Ok(if cancel.load(Ordering::Acquire) {
                DiagEvent::Done
            } else {
                DiagEvent::Diff(Box::new(diff))
            })
        })
    }
    pub fn start_self_test(
        &self,
        drive: DriveStorageReport,
        start: bool,
    ) -> io::Result<TaskHandle> {
        let lease = start
            .then(|| Self::acquire_drive(drive.device_index))
            .transpose()?;
        TaskHandle::start("diag-self-test", move |cancel, _| {
            let _lease = lease;
            if cancel.load(Ordering::Acquire) {
                return Ok(DiagEvent::Done);
            }
            let result = if start {
                diag_storage::start_short_test(&drive)?
            } else {
                diag_storage::short_test_status(&drive)?
            };
            Ok(DiagEvent::Test(Box::new(drive), result))
        })
    }
    pub fn show_folder(&self, path: PathBuf) -> io::Result<TaskHandle> {
        let paths = self.paths.clone();
        TaskHandle::start("diag-folder", move |_, _| {
            let path = paths.output_path(&path)?;
            let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
            crate::security::open_dir(parent)?;
            Ok(DiagEvent::Done)
        })
    }
    pub fn export(
        &self,
        snapshot: Option<Arc<SystemSnapshot>>,
        session: Option<Arc<SessionReport>>,
        format: Export,
    ) -> io::Result<TaskHandle> {
        self.export_job(snapshot, session, format, None)
    }
    pub fn export_current(
        &self,
        snapshot: Arc<SystemSnapshot>,
        session: Option<Arc<SessionReport>>,
        format: Export,
        kernel: Option<diag_model::KernelSensorSnapshot>,
        display_status: diag_model::PawnioStatus,
    ) -> io::Result<TaskHandle> {
        let status = self.pawnio_status();
        let items = Supplements {
            devices: self.latest_devices_drivers(),
            tree: self.latest_sensor_tree(),
            kernel,
            status: if display_status != status && status.is_active() {
                diag_model::PawnioStatus::Disabled
            } else {
                status
            },
        };
        self.export_job(Some(snapshot), session, format, Some(items))
    }
    fn export_job(
        &self,
        snapshot: Option<Arc<SystemSnapshot>>,
        session: Option<Arc<SessionReport>>,
        format: Export,
        supplements: Option<Supplements>,
    ) -> io::Result<TaskHandle> {
        let paths = self.paths.clone();
        let ram = self.ram.clone();
        TaskHandle::start("diag-export", move |_, _| {
            let only_session = snapshot.is_none();
            // Most captures already have everything needed to render. Share
            // their potentially large event logs, allocating a private copy
            // only when a separate recording needs to be attached.
            let mut data = snapshot.unwrap_or_else(|| {
                Arc::new(SystemSnapshot::new(SystemTime::now().into(), 0, None))
            });
            if let Some(s) = supplements {
                s.attach(&mut data);
                ram.supplement(&mut data);
            }
            if let Some(session) = session {
                let data = Arc::make_mut(&mut data);
                if only_session {
                    data.captured_at_utc = session.ended_at_utc;
                }
                data.session = Some(Arc::unwrap_or_clone(session));
            } else if only_session {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let now = chrono::DateTime::<chrono::Utc>::from(SystemTime::now());
            let (prefix, folder) = if only_session {
                ("session", paths.sessions())
            } else {
                ("snapshot", paths.snapshots())
            };
            let ext = match format {
                Export::Json => "json",
                Export::Markdown => "md",
            };
            let path = folder.join(format!(
                "{prefix}-{}.{ext}",
                now.format("%Y%m%dT%H%M%S%.9fZ")
            ));
            paths.save(&path, |w| -> io::Result<()> {
                match format {
                    Export::Markdown => crate::write_snapshot_markdown(w, &data),
                    Export::Json => {
                        serde_json::to_writer_pretty(&mut *w, data.as_ref())?;
                        writeln!(w)
                    }
                }
            })?;
            Ok(DiagEvent::Saved(path))
        })
    }
}

/// Only test the actual title bar, using physical pixels reported at startup.
/// A large window can intersect a monitor while its entire title bar is lost.
pub fn title_bar_visible(left: i32, top: i32, width: i32) -> bool {
    use windows::Win32::{
        Foundation::RECT,
        Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect},
    };
    if width <= 0 {
        return false;
    }
    let strip = RECT {
        left,
        top,
        right: left.saturating_add(width),
        bottom: top.saturating_add(26),
    };
    // SAFETY: synchronous call over a live RECT. Monitor handles are borrowed.
    !unsafe { MonitorFromRect(&strip, MONITOR_DEFAULTTONULL) }
        .0
        .is_null()
}

pub fn report_startup_error(message: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    use windows::core::{HSTRING, w};
    if crate::security::automated() {
        return;
    }
    let message = HSTRING::from(message);
    // SAFETY: fixed caption, live terminated message and no owner or callback.
    let _ = unsafe { MessageBoxW(None, &message, w!("pc-diag"), MB_OK | MB_ICONERROR) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_export_supplements_are_private_and_drop_data_after_disable() {
        use diag_model::{
            DevicesDriversReport, HardwareSensorNode, KernelSensorSnapshot, PawnioStatus,
            SensorGroup, SensorRow, SensorSourceTier, UnifiedSensorTreeReport,
        };
        let mut s = SystemSnapshot::new(SystemTime::now().into(), 14, None);
        s.kernel_sensors = Some(KernelSensorSnapshot {
            status: PawnioStatus::ActiveAttached,
            cpu_package_temp_c: Some(55.),
            ..Default::default()
        });
        let source = Arc::new(s);
        let mut copy = source.clone();
        let mut current = UnifiedSensorTreeReport {
            pawnio_status: PawnioStatus::ActiveAttached,
            ..Default::default()
        };
        current.nodes.push(HardwareSensorNode {
            groups: vec![SensorGroup {
                rows: vec![SensorRow {
                    value: Some(55.),
                    min: Some(40.),
                    max: Some(80.),
                    source_tier: SensorSourceTier::PawnIo,
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        });
        Supplements {
            devices: Some(Arc::new(DevicesDriversReport {
                total_devices: 101,
                ..Default::default()
            })),
            tree: Some(Arc::new(current)),
            status: PawnioStatus::Disabled,
            kernel: source.kernel_sensors.clone(),
        }
        .attach(&mut copy);
        assert!(source.kernel_sensors.is_some() && source.devices_drivers.is_none());
        assert_eq!(copy.devices_drivers.as_ref().unwrap().total_devices, 101);
        assert!(copy.kernel_sensors.is_none());
        let row = &copy.sensor_tree.as_ref().unwrap().nodes[0].groups[0].rows[0];
        assert_eq!((row.value, row.min, row.max), (None, None, None));
    }

    #[test]
    fn comparison_cancels_before_io_and_between_chunks() {
        let cancel = AtomicBool::new(true);
        assert!(
            read_snapshot(Path::new("missing.json"), &cancel)
                .unwrap()
                .is_none()
        );
        struct Source<'a>(&'a AtomicBool, usize);
        impl Read for Source<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.1 += buf.len();
                self.0.store(true, Ordering::Release);
                buf.fill(b' ');
                Ok(buf.len())
            }
        }
        cancel.store(false, Ordering::Release);
        let mut source = Source(&cancel, 0);
        assert!(read_capture(&mut source, &cancel).unwrap().is_none());
        assert_eq!(source.1, 256 * 1024);
    }

    #[test]
    fn saved_file_order_mixes_snapshots_and_newer_sessions() {
        let root = std::env::current_exe()
            .unwrap()
            .with_file_name(format!("desktop-mixed-{}", std::process::id()));
        let paths = crate::PortablePaths::new(&root);
        fs::create_dir_all(paths.snapshots()).unwrap();
        fs::create_dir_all(paths.sessions()).unwrap();
        let older = paths.snapshots().join("snapshot-20260101.json");
        let newer = paths.sessions().join("session-20260102.JSON");
        let now = SystemTime::now();
        fs::File::create_new(&older)
            .unwrap()
            .set_modified(now - std::time::Duration::from_secs(120))
            .unwrap();
        fs::File::create_new(&newer)
            .unwrap()
            .set_modified(now)
            .unwrap();
        let ctrl = DiagController::new(Default::default(), paths.clone());
        let task = ctrl.list_snapshots().unwrap();
        let events = task.events.clone();
        task.join().unwrap();
        let DiagEvent::Files(files) = events.recv().unwrap() else {
            panic!()
        };
        assert_eq!(files, [newer.clone(), older.clone()]);
        for path in [older, newer] {
            fs::remove_file(path).unwrap();
        }
        for path in [
            paths.snapshots(),
            paths.sessions(),
            &root.join("data"),
            &root,
        ] {
            fs::remove_dir(path).unwrap();
        }
    }

    #[test]
    fn snapshot_picker_rejects_malformed_utf16_and_oversized_files() {
        let file = std::env::current_exe()
            .unwrap()
            .with_file_name(format!("desktop-malformed-{}.json", std::process::id()));
        let mut created = fs::File::create_new(&file).unwrap();
        use std::io::Write;
        created.write_all(&[0xff, 0xfe, 0x41]).unwrap();
        let cancel = AtomicBool::new(false);
        assert!(read_snapshot(&file, &cancel).is_err());
        created.set_len((128 << 20) + 1).unwrap();
        assert_eq!(
            read_snapshot(&file, &cancel).unwrap_err().to_string(),
            "Snapshot:SizeOrType"
        );
        drop(created);
        fs::remove_file(file).unwrap();
    }

    #[test]
    fn legacy_utf16_and_utf8_bom_captures_compare_after_chunked_reads() {
        let snapshot = SystemSnapshot::new(chrono::DateTime::UNIX_EPOCH, 14, None);
        let mut value = serde_json::to_string(&snapshot).unwrap();
        value.push_str(&" ".repeat(256 * 1024));
        let file = std::env::current_exe()
            .unwrap()
            .with_file_name(format!("desktop-legacy-{}.json", std::process::id()));
        let cancel = AtomicBool::new(false);
        let utf16: Vec<_> = format!("\u{feff}{value}")
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        fs::write(&file, utf16).unwrap();
        let first = read_snapshot(&file, &cancel).unwrap().unwrap();
        fs::write(&file, format!("\u{feff}{value}")).unwrap();
        let second = read_snapshot(&file, &cancel).unwrap().unwrap();
        fs::remove_file(file).unwrap();
        assert_eq!(first, snapshot);
        assert_eq!(first, second);
    }
    #[test]
    fn blank_snapshot_directory_still_supports_export_and_compare() {
        let root = std::env::current_exe()
            .unwrap()
            .with_file_name(format!("desktop-compare-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let ctrl = DiagController::new(
            crate::AppConfig::default(),
            crate::PortablePaths::new(&root),
        );
        let take = |handle: TaskHandle| {
            let rx = handle.events.clone();
            handle.join().unwrap();
            rx.recv().unwrap()
        };
        assert!(matches!(take(ctrl.list_snapshots().unwrap()),DiagEvent::Files(v) if v.is_empty()));
        let snap = Arc::new(SystemSnapshot::new(SystemTime::now().into(), 14, None));
        let mut files = Vec::new();
        for kind in [Export::Json, Export::Markdown] {
            let DiagEvent::Saved(path) = take(ctrl.export(Some(snap.clone()), None, kind).unwrap())
            else {
                panic!("missing path")
            };
            assert!(path.is_file());
            files.push(path);
        }
        assert!(matches!(take(ctrl.list_snapshots().unwrap()),DiagEvent::Files(v) if v.len()==1));
        assert!(matches!(
            take(ctrl.compare(files[0].clone(), files[0].clone()).unwrap()),
            DiagEvent::Diff(_)
        ));
        let record = Arc::new(SessionReport::default());
        let DiagEvent::Saved(with_session) = take(
            ctrl.export(Some(snap.clone()), Some(record.clone()), Export::Json)
                .unwrap(),
        ) else {
            panic!()
        };
        assert!(snap.session.is_none());
        let exported = read_snapshot(&with_session, &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        assert_eq!(exported.session.as_ref(), Some(record.as_ref()));
        files.push(with_session);
        for p in files {
            fs::remove_file(p).unwrap();
        }
        fs::remove_dir(ctrl.paths().snapshots()).unwrap();
        fs::remove_dir(root.join("data")).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
