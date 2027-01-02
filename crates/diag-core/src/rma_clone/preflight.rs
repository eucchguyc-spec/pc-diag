use super::{
    build_registry_patch_plan,
    safety::{self, Facts},
};
use diag_model::{
    RmaCloneReport as Report, RmaCloneRequest as Request, RmaCloneSource as Source,
    RmaDiskInfo as Disk,
};
use diag_platform::rma_clone::{files, hive, inventory as inv, tools};
use std::{
    fs::{self, File},
    io,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

pub(super) fn root(drive: char) -> PathBuf {
    PathBuf::from(format!("{}:\\", drive.to_ascii_uppercase()))
}
pub(super) fn program() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let parent = exe
        .parent()
        .ok_or_else(|| io::Error::other("RMA:ExecutablePath"))?;
    let normal = parent
        .to_str()
        .ok_or_else(|| io::Error::other("RMA:UnicodePath"))?;
    Ok(PathBuf::from(
        normal.strip_prefix(r"\\?\").unwrap_or(normal),
    ))
}

fn path_disk(path: &Path) -> io::Result<u32> {
    files::check_path(path)?;
    inv::disk_for_path(path)
}

#[derive(Debug, PartialEq, Eq)]
struct Volume {
    disk: u32,
    guid: String,
}

impl Volume {
    fn probe(path: &Path) -> io::Result<Self> {
        // This also rejects network paths, SUBST and reparse points. Only then
        // is the drive root a reliable way to identify the entire volume.
        let _pins = files::chain(path)?;
        let letter = path
            .to_str()
            .and_then(|p| p.chars().next())
            .filter(char::is_ascii_alphabetic)
            .ok_or_else(|| io::Error::other("RMA:LocalDrivePathRequired"))?;
        let raw = super::layout::volume_id(letter)?;
        let end = raw.iter().position(|&v| v == 0).ok_or_else(changed)?;
        let guid = String::from_utf16(&raw[..end])
            .map_err(io::Error::other)?
            .to_ascii_uppercase();
        Ok(Self {
            disk: inv::disk_for_path(path)?,
            guid,
        })
    }

    fn offline(letter: char, disk: u32) -> io::Result<Self> {
        let drive = Self::probe(&root(letter))?;
        let windows = Self::probe(&root(inv::windows_drive()?))?;
        if drive.guid == windows.guid {
            return Err(io::Error::other(
                "RMA:運行中 Windows 的別名分區同樣需要 VSS",
            ));
        }
        if drive.disk != disk {
            return Err(changed());
        }
        Ok(drive)
    }
}

fn changed() -> io::Error {
    io::Error::other("RMA:磁碟或掛載點已變更，請重新盤點及確認")
}

/// Different letters can alias a volume, and different volumes can reside
/// on the same physical disk. Only an offline volume is captured in place.
#[derive(Default, PartialEq, Eq)]
pub(super) struct Bindings {
    offline: Option<Volume>,
    scratch: Option<Volume>,
    output: Option<Volume>,
}

impl Bindings {
    fn conflicts(&self) -> Option<&'static str> {
        let source = self.offline.as_ref()?;
        if self.scratch.as_ref().is_some_and(|v| v.guid == source.guid) {
            return Some("RMA:暫存目錄不可位於離線來源磁碟區或其別名，避免遞迴封裝");
        }
        if self.output.as_ref().is_some_and(|v| v.guid == source.guid) {
            return Some("RMA:保留的 WIM 不可寫入離線來源磁碟區或其別名");
        }
        None
    }

    fn require_unchanged(&self, current: &Self) -> io::Result<()> {
        if self != current || current.conflicts().is_some() {
            return Err(changed());
        }
        Ok(())
    }
}

fn ensure_image_path(path: &Path) -> io::Result<()> {
    let name = path
        .file_name()
        .and_then(|p| p.to_str())
        .unwrap_or_default();
    if !path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("wim"))
        || name.is_empty()
        || name.contains([':', '*', '?', '"', '|', '<', '>'])
        || name.chars().any(char::is_control)
        || name.split('.').next().is_none_or(|s| {
            let n = s.trim().to_ascii_uppercase();
            n.is_empty()
                || matches!(
                    n.as_str(),
                    "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                )
                || (n.len() == 4 && (n.starts_with("COM") || n.starts_with("LPT")))
        })
    {
        return Err(io::Error::other("RMA:需要有效的本機 .wim 路徑"));
    }
    Ok(())
}

pub(super) fn pin_wim(path: &Path) -> io::Result<File> {
    ensure_image_path(path)?;
    files::check_path(path)?;
    // Share read only. Hold through Apply so an inspected WIM cannot be replaced.
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
    };
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(io::Error::other("RMA:WimNotFile"));
    }
    Ok(file)
}

fn source(
    req: &Request,
    f: &mut Facts,
    bindings: &mut Bindings,
    cancel: &AtomicBool,
) -> io::Result<Option<File>> {
    let drive = match &req.source {
        Source::WimFile { path, image_index } => {
            if *image_index == 0 {
                return Err(io::Error::other("RMA:WimIndex"));
            }
            let file = pin_wim(path)?;
            f.source_disk = Some(inv::disk_for_path(path)?);
            f.used = Some(tools::wim_info(path, *image_index, cancel)?);
            tools::check_wim_contents(path, *image_index, cancel)?;
            return Ok(Some(file));
        }
        Source::LiveSystemC => {
            if inv::windows_drive()? != 'C' {
                return Err(io::Error::other("RMA:目前運行中的 Windows 不在 C:"));
            }
            'C'
        }
        Source::OfflinePartition {
            drive_letter,
            disk_number,
        } => {
            if !drive_letter.is_ascii_alphabetic()
                || drive_letter.eq_ignore_ascii_case(&inv::windows_drive()?)
                || drive_letter.eq_ignore_ascii_case(&'C')
            {
                return Err(io::Error::other("RMA:運行中的系統必須使用 VSS"));
            }
            bindings.offline = Some(Volume::offline(*drive_letter, *disk_number)?);
            drive_letter.to_ascii_uppercase()
        }
    };
    let dir = root(drive);
    let n = path_disk(&dir)?;
    f.source_disk = Some(n);
    files::check_kernel(&dir).map_err(|e| {
        io::Error::other(format!(
            "RMA: 無法讀取 Windows 核心，請核對 BitLocker 或來源分區 · {e}"
        ))
    })?;
    f.used = Some(files::source_used(&dir, cancel)?);
    Ok(None)
}

fn physical(disks: &[Disk], n: u32) -> Option<&Disk> {
    disks.iter().find(|d| {
        d.disk_number == n
            && !d.unique_id.trim().is_empty()
            && !matches!(
                d.bus_type.as_str(),
                "Virtual" | "FileBackedVirtual" | "StorageSpaces" | "Unknown" | "iSCSI"
            )
    })
}

/// Private proof retains both selected hardware identities and a read lock on
/// an existing source image. It cannot be restored from a plan or report.
pub(super) struct Checked {
    pub facts: Facts,
    pub input: Option<File>,
    pub program: PathBuf,
    pub bindings: Bindings,
    pub _source_pins: Vec<File>,
}

pub(super) fn collect(req: &Request, cancel: &AtomicBool, r: &mut Report) -> io::Result<Checked> {
    let base = program()?;
    let mut f = Facts {
        admin: crate::security::is_elevated(),
        ..Default::default()
    };
    match inv::disks() {
        Ok(ds) => f.disks = ds,
        Err(e) => f.blockers.push(format!("RMA:盤點失敗 · {e}")),
    }
    tools::check_cancel(cancel)?;
    if let Err(e) = tools::check_programs(req.target.is_some()) {
        f.blockers.push(e.to_string())
    }
    let pins = if let Source::WimFile { path, .. } = &req.source {
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("RMA:WimParent"))?;
        files::chain(parent)?
    } else {
        Vec::new()
    };
    let mut bindings = Bindings::default();
    let input = match source(req, &mut f, &mut bindings, cancel) {
        Ok(file) => {
            f.source_valid = true;
            file
        }
        Err(e) => {
            f.blockers.push(format!("RMA:來源 · {e}"));
            None
        }
    };
    tools::check_cancel(cancel)?;
    f.program_disk = path_disk(&base).ok();
    let o = &req.options;
    let scratch = &o.scratch_dir;
    if let Ok(vol) = Volume::probe(scratch)
        && scratch.is_dir()
    {
        f.scratch_disk = Some(vol.disk);
        bindings.scratch = Some(vol);
        f.scratch_free = files::free_bytes(scratch).ok();
    }
    if let Some(path) = &o.keep_wim_path {
        if let Err(e) = ensure_image_path(path) {
            f.blockers.push(e.to_string())
        } else if let Some(dir) = path.parent()
            && let Ok(vol) = Volume::probe(dir)
            && dir.is_dir()
        {
            if fs::symlink_metadata(path).is_ok() || !matches!(path.try_exists(), Ok(false)) {
                f.blockers
                    .push("RMA:輸出檔已存在或無法確認，絕不覆寫".into())
            }
            f.output_disk = Some(vol.disk);
            bindings.output = Some(vol);
            f.output_free = files::free_bytes(dir).ok();
        }
    }
    if let Some(reason) = bindings.conflicts() {
        f.blockers.push(reason.into());
    }
    if req.target.is_some() {
        f.letters = inv::free_letters()?;
        if let Err(e) = hive::available() {
            f.blockers.push(e.to_string())
        }
        if o.sync_pc_diag_tools {
            let tool_input = |p: &Path| {
                let Some(canonical) = fs::canonicalize(p).ok() else {
                    return true;
                };
                let dir = PathBuf::from(canonical.to_string_lossy().to_uppercase());
                [base.join("data"), base.join(r"drivers\pawnio")]
                    .iter()
                    .filter_map(|q| fs::canonicalize(q).ok())
                    .any(|q| dir.starts_with(q.to_string_lossy().to_uppercase()))
            };
            if f.scratch_disk.is_some() && tool_input(scratch)
                || f.output_disk.is_some()
                    && o.keep_wim_path
                        .as_deref()
                        .and_then(Path::parent)
                        .is_some_and(tool_input)
            {
                f.blockers
                    .push("RMA:同步工具時暫存及映像不可置於 data 或 drivers/pawnio 內".into())
            }
            match files::tool_bytes(&base, cancel) {
                Ok(n) => f.extra_bytes = n,
                Err(e) => f.blockers.push(format!("RMA:同步來源 · {e}")),
            }
        }
        for n in [f.source_disk, f.program_disk, f.scratch_disk, f.output_disk]
            .into_iter()
            .flatten()
        {
            if physical(&f.disks, n).is_none() {
                f.blockers
                    .push(format!("RMA:無法確認 Disk {n} 的實體儲存位置"))
            }
        }
        r.registry_plan = build_registry_patch_plan(req.target_mode, o);
        r.temporary_letters = safety::letters(&f.letters)
            .map(Vec::from)
            .unwrap_or_default();
        r.target_required_bytes = f
            .used
            .and_then(|n| n.checked_add(f.extra_bytes))
            .and_then(safety::target_required);
    }
    r.source_used_bytes = f.used;
    r.source_disk_number = f.source_disk;
    r.scratch_free_bytes = f.scratch_free;
    if !matches!(req.source, Source::WimFile { .. }) {
        r.scratch_required_bytes = f.used.map(safety::scratch_required);
    }
    r.blockers = safety::validate(req, &f);
    Ok(Checked {
        input,
        program: base,
        bindings,
        facts: f,
        _source_pins: pins,
    })
}

impl Checked {
    pub fn recheck_mounts(&self, req: &Request) -> io::Result<()> {
        let offline = match &req.source {
            Source::OfflinePartition {
                drive_letter,
                disk_number,
            } => Some(Volume::offline(*drive_letter, *disk_number)?),
            _ => None,
        };
        let scratch = Some(Volume::probe(&req.options.scratch_dir)?);
        let output = req
            .options
            .keep_wim_path
            .as_deref()
            .map(|p| Volume::probe(p.parent().ok_or_else(changed)?))
            .transpose()?;
        self.bindings.require_unchanged(&Bindings {
            offline,
            scratch,
            output,
        })
    }

    /// Recheck *the same* devices and paths after the long capture stage.
    pub fn revalidate(
        &self,
        req: &Request,
        actual_image_size: u64,
        wim: &Path,
        letters: [char; 2],
    ) -> io::Result<()> {
        let f = &self.facts;
        let target = req
            .target
            .as_ref()
            .ok_or_else(|| io::Error::other("RMA:NoTarget"))?;
        let current = inv::disks()?;
        self.recheck_mounts(req)?;
        for n in [f.source_disk, f.program_disk, f.scratch_disk, f.output_disk]
            .into_iter()
            .flatten()
        {
            let a = physical(&f.disks, n).ok_or_else(changed)?;
            let b = physical(&current, n).ok_or_else(changed)?;
            if !safety::same_disk(a, b) {
                return Err(changed());
            }
        }
        let src = match &req.source {
            Source::LiveSystemC => root(inv::windows_drive()?),
            Source::OfflinePartition { drive_letter, .. } => root(*drive_letter),
            Source::WimFile { path, .. } => path.clone(),
        };
        if Some(path_disk(&src)?) != f.source_disk
            || Some(path_disk(&self.program)?) != f.program_disk
            || Some(path_disk(&req.options.scratch_dir)?) != f.scratch_disk
            || path_disk(wim)? == target.disk_number
        {
            return Err(changed());
        }
        if let Some(path) = &req.options.keep_wim_path
            && Some(path_disk(path)?) != f.output_disk
        {
            return Err(changed());
        }
        hive::available()?;
        let free = inv::free_letters()?;
        if !letters.iter().all(|c| free.contains(c)) {
            return Err(changed());
        }
        let final_facts = Facts {
            admin: crate::security::is_elevated(),
            disks: current,
            source_disk: f.source_disk,
            source_valid: true,
            used: Some(f.used.ok_or_else(changed)?.max(actual_image_size)),
            scratch_disk: f.scratch_disk,
            scratch_free: f.scratch_free,
            output_disk: f.output_disk,
            output_free: f.output_free,
            program_disk: f.program_disk,
            letters: free,
            extra_bytes: f.extra_bytes,
            blockers: Vec::new(),
        };
        let errors = safety::validate(req, &final_facts);
        if !errors.is_empty() {
            return Err(io::Error::other(errors.join(" · ")));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(offline: Option<&str>, scratch: &str, output: Option<&str>) -> Bindings {
        let volume = |id: &str| Volume {
            disk: 7,
            guid: id.to_ascii_uppercase(),
        };
        Bindings {
            offline: offline.map(volume),
            scratch: Some(volume(scratch)),
            output: output.map(volume),
        }
    }

    #[test]
    fn offline_source_aliases_are_blocked_even_with_different_letters() {
        let scratch_alias = fixture(Some("source"), "SOURCE", None);
        assert!(scratch_alias.conflicts().unwrap().contains("暫存"));
        let output_alias = fixture(Some("source"), "scratch", Some("SOURCE"));
        assert!(output_alias.conflicts().unwrap().contains("WIM"));
        assert!(
            fixture(Some("source"), "other", Some("other"))
                .conflicts()
                .is_none()
        );
        // No in-place source volume for current Windows (VSS) or an input WIM.
        assert!(
            fixture(None, "system", Some("system"))
                .conflicts()
                .is_none()
        );
    }

    #[test]
    fn volume_swap_on_the_same_disk_fails_before_write() {
        let before = fixture(Some("source"), "scratch", Some("output"));
        assert!(before.require_unchanged(&before).is_ok());
        for changed in [
            fixture(Some("other"), "scratch", Some("output")),
            fixture(Some("source"), "other", Some("output")),
            fixture(Some("source"), "scratch", Some("other")),
            fixture(Some("source"), "scratch", None),
        ] {
            assert!(before.require_unchanged(&changed).is_err());
        }
        let mut changed = fixture(Some("source"), "scratch", Some("output"));
        changed.scratch.as_mut().unwrap().disk = 8;
        assert!(before.require_unchanged(&changed).is_err());
    }
}
