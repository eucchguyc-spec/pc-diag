//! Every path into a destructive operation passes through collect() and then
//! Checked::revalidate(). The dry-run branch returns before creating any workspace.
use super::{
    layout::Layout,
    preflight::{self, Checked, root},
};
use diag_model::{
    RmaCloneProgress as Progress, RmaCloneReport as Report, RmaCloneRequest as Request,
    RmaCloneSource as Source,
};
use diag_platform::rma_clone::{
    files, hive,
    tools::{self, DismLine, check_cancel},
    vss::Snapshot,
    workspace::Workspace,
};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Instant,
};

const STAGES: [&str; 8] = [
    "安全預檢",
    "準備來源與快照",
    "封裝或驗證 WIM",
    "重建 GPT 與格式化",
    "套用 Windows 映像",
    "建立獨立 UEFI 引導",
    "修正離線 SYSTEM",
    "工具同步、清理及驗收",
];

struct Updates<'a> {
    emit: &'a mut dyn FnMut(Progress),
    started: Instant,
    stage: u8,
    percent: f32,
}
impl Updates<'_> {
    fn send(&mut self, text: &str) {
        (self.emit)(Progress {
            stage: self.stage,
            stage_name: STAGES[self.stage as usize].into(),
            elapsed_secs: self.started.elapsed().as_secs(),
            percent: self.percent,
            log_line: text.chars().take(512).collect(),
        })
    }
    fn next(&mut self, stage: u8) {
        self.stage = stage;
        self.percent = 0.;
        self.send(STAGES[stage as usize])
    }
    fn line(&mut self, s: &str) {
        if let DismLine::Progress(p) = tools::parse_dism_progress(s) {
            if p == self.percent {
                return;
            }
            self.percent = p.min(99.9);
        }
        self.send(s)
    }
    fn complete(&mut self, r: &mut Report) {
        self.percent = 100.;
        r.completed_stages.push(self.stage);
        self.send("OK")
    }
}

fn finish<T>(result: io::Result<T>, cleanup: io::Result<()>) -> io::Result<T> {
    match (result, cleanup) {
        (Ok(v), Ok(())) => Ok(v),
        (Err(e), Ok(())) => Err(e),
        (Ok(_), Err(e)) => Err(io::Error::other(format!("RMA:清理失敗 · {e}"))),
        (Err(e), Err(other)) => Err(io::Error::other(format!("{e} · 清理失敗 {other}"))),
    }
}

/// Only the exclusive handle created by this invocation may discard an
/// unfinished output. A recycled drive letter must never redirect deletion.
struct PartialOutput {
    file: File,
    published: bool,
}

impl PartialOutput {
    fn create(path: &Path) -> io::Result<Self> {
        use windows::Win32::{Foundation::GENERIC_WRITE, Storage::FileSystem::DELETE};
        let file = File::options()
            .create_new(true)
            .write(true)
            .access_mode(GENERIC_WRITE.0 | DELETE.0)
            .share_mode(0)
            .open(path)?;
        Ok(Self {
            file,
            published: false,
        })
    }
    fn discard(&mut self) -> io::Result<()> {
        use windows::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{
                FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
            },
        };
        let remove = FILE_DISPOSITION_INFO { DeleteFile: 1 };
        // SAFETY: writable, exclusive, DELETE-capable handle to our newly
        // created output, and the SDK size of a live file disposition record.
        unsafe {
            SetFileInformationByHandle(
                HANDLE(self.file.as_raw_handle()),
                FileDispositionInfo,
                (&raw const remove).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        }
        .map_err(io::Error::other)?;
        self.published = true;
        Ok(())
    }
}
impl Drop for PartialOutput {
    fn drop(&mut self) {
        if !self.published {
            let _ = self.discard();
        }
    }
}

fn keep_image(
    src: &Path,
    dst: &Path,
    req: &Request,
    checked: &Checked,
    cancel: &AtomicBool,
) -> io::Result<()> {
    let dir = dst
        .parent()
        .ok_or_else(|| io::Error::other("RMA:WimParent"))?;
    let _pins = files::chain(dir)?;
    checked.recheck_mounts(req)?;
    check_cancel(cancel)?;
    // Both operations fail on a pre-existing output. A hard link keeps the
    // WIM when the private scratch name is removed, without doubling space.
    if fs::hard_link(src, dst).is_ok() {
        return Ok(());
    }
    let mut input = preflight::pin_wim(src)?;
    let mut output = PartialOutput::create(dst)?;
    let result = (|| {
        let mut buffer = vec![0; 1024 * 1024];
        loop {
            check_cancel(cancel)?;
            let n = input.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            output.file.write_all(&buffer[..n])?;
        }
        output.file.sync_all()?;
        if output.file.metadata()?.len() != input.metadata()?.len() {
            return Err(io::Error::other("RMA:WimCopyLength"));
        }
        Ok(())
    })();
    if result.is_err() {
        return finish(result, output.discard());
    }
    output.published = true;
    Ok(())
}

struct Image {
    path: PathBuf,
    index: u32,
    bytes: u64,
    _guard: File,
}
fn image(
    req: &Request,
    check: &mut Checked,
    work: &mut Workspace,
    cancel: &AtomicBool,
    updates: &mut Updates<'_>,
    r: &mut Report,
) -> io::Result<Image> {
    updates.next(1);
    check_cancel(cancel)?;
    let mut shadow = if matches!(req.source, Source::LiveSystemC) {
        r.vss_released = false;
        Some(Snapshot::create('C', cancel)?)
    } else {
        None
    };
    let result = (|| {
        let dir = match &req.source {
            Source::LiveSystemC => Some(
                work.mount_shadow(
                    shadow
                        .as_ref()
                        .ok_or_else(|| io::Error::other("RMA:VSS"))?
                        .root(),
                )?,
            ),
            Source::OfflinePartition { drive_letter, .. } => {
                let path = root(*drive_letter);
                files::check_kernel(&path)?;
                check.recheck_mounts(req)?;
                Some(path)
            }
            Source::WimFile { .. } => None,
        };
        updates.complete(r);
        updates.next(2);
        check_cancel(cancel)?;
        if let Some(dir) = dir {
            let file = work.path().join("capture.wim");
            tools::capture(&dir, &file, work.path(), cancel, |s| updates.line(s))?;
            Ok((file, 1))
        } else if let Source::WimFile { path, image_index } = &req.source {
            updates.send("使用現有 WIM，略過封裝");
            Ok((path.clone(), *image_index))
        } else {
            Err(io::Error::other("RMA:Source"))
        }
    })();
    let result = finish(result, work.unmount_shadow());
    let cleanup = if let Some(snapshot) = shadow.as_mut() {
        if result.is_ok() {
            snapshot.cleanup()
        } else {
            snapshot.abort()
        }
    } else {
        Ok(())
    };
    r.vss_released = cleanup.is_ok();
    let (path, index) = finish(result, cleanup)?;
    drop(shadow);
    check_cancel(cancel)?;
    let guard = match check.input.take() {
        Some(file) => file,
        None => preflight::pin_wim(&path)?,
    };
    let bytes = tools::wim_info(&path, index, cancel)?;
    if !matches!(req.source, Source::WimFile { .. }) {
        updates.send("核對已封裝的 Windows 核心及 SYSTEM");
        tools::check_wim_contents(&path, index, cancel)?;
    }
    if let Some(out) = &req.options.keep_wim_path {
        keep_image(&path, out, req, check, cancel)?;
        r.wim_path = Some(out.clone());
        if tools::wim_info(out, index, cancel)? != bytes {
            return Err(io::Error::other("RMA:WimCopyVerification"));
        }
    }
    updates.complete(r);
    Ok(Image {
        path,
        index,
        bytes,
        _guard: guard,
    })
}

fn verify_efi(efi: &Path) -> io::Result<()> {
    let bcd = efi.join(r"EFI\Microsoft\Boot\BCD");
    files::check_path(&bcd)?;
    if !bcd.is_file() || bcd.metadata()?.len() == 0 {
        return Err(io::Error::other("RMA:MissingBCD"));
    }
    Ok(())
}

fn deploy(
    req: &Request,
    checked: &Checked,
    image: &Image,
    work: &Workspace,
    cancel: &AtomicBool,
    updates: &mut Updates<'_>,
    r: &mut Report,
) -> io::Result<()> {
    check_cancel(cancel)?;
    updates.next(3);
    r.efi_unmounted = false;
    let mut disk = Layout::create(checked, req, &image.path, image.bytes, cancel, |line| {
        match line {
            "RMA:LayoutStarted" => {
                r.target_modified = true;
                updates.percent = 5.;
            }
            "RMA:EFIReady" => updates.percent = 55.,
            "RMA:LayoutReady" => updates.percent = 95.,
            _ => {}
        }
        updates.line(line)
    })?;
    r.target_modified = true;
    let win = root(disk.win);
    let efi = root(disk.efi);
    let deployed = (|| {
        updates.complete(r);
        check_cancel(cancel)?;
        updates.next(4);
        disk.check()?;
        if files::free_bytes(&win)? < image.bytes.saturating_add(checked.facts.extra_bytes) {
            return Err(io::Error::other("RMA:InsufficientFormattedSpace"));
        }
        tools::apply(
            &image.path,
            image.index,
            disk.win,
            work.path(),
            cancel,
            |s| updates.line(s),
        )?;
        files::check_kernel(&win)?;
        updates.complete(r);
        check_cancel(cancel)?;
        updates.next(5);
        disk.check()?;
        files::check_path(&win.join(r"Windows\Boot\EFI"))?;
        tools::boot(disk.efi, disk.win, cancel, |s| updates.line(s))?;
        verify_efi(&efi)?;
        updates.complete(r);
        check_cancel(cancel)?;
        updates.next(6);
        disk.check()?;
        r.hive_unloaded = false;
        let result = hive::apply(&win, disk.windows_guid(), &r.registry_plan, cancel);
        r.hive_unloaded = hive::available().is_ok();
        result?;
        if !r.hive_unloaded {
            return Err(io::Error::other("RMA:HiveStillMounted"));
        }
        updates.complete(r);
        check_cancel(cancel)?;
        updates.next(7);
        disk.check()?;
        if req.options.sync_pc_diag_tools {
            updates.send("複製 pc-diag 工具及資料");
            files::sync_tools(&checked.program, &win, cancel)?;
        }
        check_cancel(cancel)?;
        disk.check()?;
        files::check_kernel(&win)?;
        r.kernel_verified = true;
        verify_efi(&efi)?;
        r.bcd_verified = true;
        hive::available()?;
        Ok(())
    })();
    let unmount = disk.unmount();
    r.efi_unmounted = unmount.is_ok();
    finish(deployed, unmount)
}

fn execute(
    req: &Request,
    mut checked: Checked,
    cancel: &AtomicBool,
    updates: &mut Updates<'_>,
    r: &mut Report,
) -> io::Result<()> {
    if req.dry_run
        || !r.blockers.is_empty()
        || !super::safety::validate(req, &checked.facts).is_empty()
    {
        return Err(io::Error::other("RMA:ExecutionDenied"));
    }
    // Serialize imaging, Hive ownership and letter assignment across processes.
    let _lease = crate::heavy::HeavyLease::cpu()
        .map_err(|_| io::Error::other("RMA:其他診斷或遷移工作進行中"))?;
    check_cancel(cancel)?;
    checked.recheck_mounts(req)?;
    let mut work = Workspace::new(&req.options.scratch_dir)?;
    let result = (|| {
        let image = image(req, &mut checked, &mut work, cancel, updates, r)?;
        if req.target.is_some() {
            deploy(req, &checked, &image, &work, cancel, updates, r)?;
        }
        Ok(())
    })();
    finish(result, work.cleanup())?;
    if req.target.is_some() {
        updates.complete(r)
    }
    Ok(())
}

pub(super) fn run(req: Request, cancel: &AtomicBool, mut emit: impl FnMut(Progress)) -> Report {
    let mut r = Report {
        target_disk_number: req.target.as_ref().map(|t| t.disk_number),
        target_mode: req.target_mode,
        dry_run: req.dry_run,
        wim_path: match &req.source {
            Source::WimFile { path, .. } => Some(path.clone()),
            _ => None,
        },
        ..Default::default()
    };
    let mut u = Updates {
        emit: &mut emit,
        started: Instant::now(),
        stage: 0,
        percent: 0.,
    };
    u.next(0);
    let result = (|| {
        let checked = preflight::collect(&req, cancel, &mut r)?;
        if !r.blockers.is_empty() {
            return Err(io::Error::other(r.blockers.join(" · ")));
        }
        check_cancel(cancel)?;
        if req.dry_run {
            return Ok(());
        }
        r.vss_released = true;
        r.hive_unloaded = true;
        r.efi_unmounted = true;
        execute(&req, checked, cancel, &mut u, &mut r)
    })();
    r.elapsed_secs = u.started.elapsed().as_secs();
    match result {
        Ok(()) => {
            r.success = true;
            r.message = if r.dry_run {
                "預檢通過，未寫入磁碟"
            } else if req.target.is_none() {
                "WIM 已封裝並驗證"
            } else {
                "核心、BCD、離線 Hive 及快照清理已驗證"
            }
            .into();
        }
        Err(e) => {
            r.cancelled = e.kind() == io::ErrorKind::Interrupted;
            r.message = if r.target_modified {
                format!("第 {} 階段 · {e} · 目標已開始重建，無法還原舊資料", u.stage)
            } else {
                format!("{} · {e}", STAGES[u.stage as usize])
            };
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failures_preserve_both_operation_and_cleanup_evidence() {
        let e = finish::<()>(
            Err(io::Error::other("operation")),
            Err(io::Error::other("cleanup")),
        )
        .unwrap_err();
        assert!(e.to_string().contains("operation") && e.to_string().contains("cleanup"));
    }
    #[test]
    fn execution_rejects_dry_run_before_any_side_effect() {
        let req = Request {
            dry_run: true,
            ..Default::default()
        };
        let mut discard = |_: Progress| {};
        let mut emit = Updates {
            emit: &mut discard,
            started: Instant::now(),
            stage: 0,
            percent: 0.,
        };
        let no_io = Checked {
            input: None,
            facts: Default::default(),
            program: PathBuf::new(),
            _source_pins: Vec::new(),
            bindings: Default::default(),
        };
        assert!(
            execute(
                &req,
                no_io,
                &AtomicBool::new(false),
                &mut emit,
                &mut Report::default()
            )
            .is_err()
        );
    }
}
