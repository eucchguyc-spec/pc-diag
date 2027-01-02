//! Shared fail-closed decisions. No OS access, prompts or implicit consent.
use diag_model::{
    RmaCloneRequest as Request, RmaCloneSource as Source, RmaDiskInfo as Disk,
    RmaTargetMode as Mode,
};

pub const GIB: u64 = 1 << 30;
pub const ESP_BYTES: u64 = 260 << 20;

pub fn target_denial(
    d: &Disk,
    source_disk: Option<u32>,
    mode: Mode,
    allow_internal: bool,
) -> Option<&'static str> {
    if d.is_system_disk
        || d.is_boot_disk
        || d.volumes
            .iter()
            .any(|v| v.drive_letter.is_some_and(|c| c.eq_ignore_ascii_case(&'C')))
    {
        return Some("受保護 · Windows 或 EFI 開機磁碟");
    }
    if d.has_pagefile || d.has_crashdump {
        return Some("受保護 · 分頁檔或當機傾印磁碟");
    }
    if d.protection_unknown {
        return Some("受保護 · 無法完整確認系統用途");
    }
    if source_disk == Some(d.disk_number) {
        return Some("受保護 · 與來源位於同一實體磁碟");
    }
    if d.is_program_disk {
        return Some("受保護 · pc-diag 正從此磁碟執行");
    }
    if d.is_read_only || d.is_offline {
        return Some("目標唯讀或離線");
    }
    if d.size_bytes == 0 || d.unique_id.trim().is_empty() || d.model.trim().is_empty() {
        return Some("無法確認目標磁碟身份或容量");
    }
    match mode {
        Mode::ExternalUsb if !d.bus_type.eq_ignore_ascii_case("USB") => {
            Some("外置模式只可選 USB 磁碟")
        }
        Mode::InternalMigration if !allow_internal => Some("尚未明確授權清除內置磁碟"),
        Mode::InternalMigration
            if !["NVMe", "SATA", "ATA", "SAS", "RAID", "SCSI"]
                .iter()
                .any(|b| b.eq_ignore_ascii_case(&d.bus_type)) =>
        {
            Some("內置模式需要可識別的內置磁碟")
        }
        _ => None,
    }
}

pub fn matches_confirmation(number: u32, text: &str) -> bool {
    text.trim() == format!("WIPE DISK {number}")
}

pub fn same_disk(a: &Disk, b: &Disk) -> bool {
    !a.unique_id.trim().is_empty()
        && a.disk_number == b.disk_number
        && a.size_bytes == b.size_bytes
        && a.unique_id.trim().eq_ignore_ascii_case(b.unique_id.trim())
        && a.serial.trim().eq_ignore_ascii_case(b.serial.trim())
        && a.model.trim().eq_ignore_ascii_case(b.model.trim())
        && a.bus_type.eq_ignore_ascii_case(&b.bus_type)
}

pub fn target_required(used: u64) -> Option<u64> {
    used.checked_add(used.div_ceil(10).max(4 * GIB))
}
pub fn scratch_required(used: u64) -> u64 {
    ((u128::from(used) * 3).div_ceil(5)) as u64
}
pub fn valid_label(label: &str) -> bool {
    !label.trim().is_empty()
        && label.trim() == label
        && label.encode_utf16().count() <= 32
        && label
            .chars()
            .all(|c| c.is_alphanumeric() || " _-.".contains(c))
}

/// Facts derived by the back end only. None is unknown, never zero or a safe disk.
#[derive(Default)]
pub(super) struct Facts {
    pub admin: bool,
    pub disks: Vec<Disk>,
    pub source_disk: Option<u32>,
    pub source_valid: bool,
    pub used: Option<u64>,
    pub scratch_disk: Option<u32>,
    pub scratch_free: Option<u64>,
    pub output_disk: Option<u32>,
    pub output_free: Option<u64>,
    pub program_disk: Option<u32>,
    pub letters: Vec<char>,
    pub extra_bytes: u64,
    pub blockers: Vec<String>,
}

pub(super) fn letters(available: &[char]) -> Option<[char; 2]> {
    let mut iter = ('D'..='Z').rev().filter(|c| available.contains(c));
    Some([iter.next()?, iter.next()?])
}

pub(super) fn validate(req: &Request, f: &Facts) -> Vec<String> {
    let mut errors = f.blockers.clone();
    let mut reject = |msg: &str| errors.push(msg.to_owned());
    let wim = matches!(req.source, Source::WimFile { .. });
    if !f.admin {
        reject("需要系統管理員權限 · RequiresElevation")
    }
    if !f.source_valid || f.source_disk.is_none() {
        reject("無法驗證來源、Windows 核心檔或 WIM 索引")
    }
    if let Source::OfflinePartition {
        disk_number,
        drive_letter,
    } = &req.source
        && (!drive_letter.is_ascii_alphabetic()
            || drive_letter.eq_ignore_ascii_case(&'C')
            || Some(*disk_number) != f.source_disk)
    {
        reject("來源分區已變更或需要改用運行中系統快照")
    }
    if let Source::WimFile { image_index, .. } = &req.source
        && (*image_index == 0 || req.options.keep_wim_path.is_some())
    {
        reject("WIM 索引必須大於 0，已有映像毋須重複封裝")
    }
    if f.used.is_none_or(|u| u == 0) {
        reject("無法確定來源已用容量")
    }
    if f.scratch_disk.is_none() || f.scratch_free.is_none() {
        reject("無法確認暫存位置及可用空間")
    }
    if !wim
        && let (Some(free), Some(used)) = (f.scratch_free, f.used)
        && free < scratch_required(used)
    {
        reject("暫存空間低於來源已用容量的 60%")
    }
    if req.options.keep_wim_path.is_some() {
        if f.output_disk.is_none() || f.output_free.is_none() {
            reject("無法確認 WIM 輸出位置")
        }
        if let (Some(used), Some(free)) = (f.used, f.output_free)
            && free < scratch_required(used)
        {
            reject("WIM 儲存位置空間不足")
        }
    }
    if let Some(selection) = &req.target {
        let n = selection.disk_number;
        if !matches_confirmation(n, &req.confirmation) {
            reject("確認碼不符 · 必須手動輸入 WIPE DISK 及正確編號")
        }
        if !valid_label(&req.options.volume_label) {
            reject("目標標籤不合法")
        }
        if f.program_disk.is_none()
            || (f.program_disk == Some(n)
                && !f
                    .disks
                    .iter()
                    .any(|d| d.disk_number == n && d.is_program_disk))
        {
            reject("無法排除程式位於目標磁碟")
        }
        if f.scratch_disk == Some(n) || f.output_disk == Some(n) {
            reject("暫存或保留的 WIM 不可位於目標磁碟")
        }
        if letters(&f.letters).is_none() {
            reject("至少需要兩個未使用的磁碟代號")
        }
        let Some(actual) = f.disks.iter().find(|d| d.disk_number == n) else {
            reject("目標磁碟不存在");
            return errors;
        };
        if !same_disk(selection, actual)
            || f.disks.iter().filter(|d| d.disk_number == n).count() != 1
            || f.disks
                .iter()
                .filter(|d| {
                    d.unique_id
                        .trim()
                        .eq_ignore_ascii_case(actual.unique_id.trim())
                })
                .count()
                != 1
        {
            reject("磁碟身份不唯一或已更換，請重新選取")
        }
        if let Some(reason) = target_denial(
            actual,
            f.source_disk,
            req.target_mode,
            req.options.allow_internal_target,
        ) {
            reject(reason)
        }
        if f.used
            .and_then(|u| u.checked_add(f.extra_bytes))
            .and_then(target_required)
            .is_none_or(|required| actual.size_bytes < required)
        {
            reject("目標容量不足或無法計算安全緩衝")
        }
    } else if wim
        || req.options.keep_wim_path.is_none()
        || req.options.sync_pc_diag_tools
        || !req.confirmation.is_empty()
    {
        reject("僅封裝需要分區來源及新 WIM 路徑，不可傳入清碟確認或同步工具")
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    fn valid() -> (Request, Facts) {
        let disk = Disk {
            disk_number: 2,
            model: "Fixture".into(),
            bus_type: "USB".into(),
            size_bytes: 64 * GIB,
            unique_id: "disk-2".into(),
            ..Default::default()
        };
        (
            Request {
                target: Some(disk.clone()),
                confirmation: "WIPE DISK 2".into(),
                ..Default::default()
            },
            Facts {
                admin: true,
                source_disk: Some(1),
                source_valid: true,
                used: Some(40 * GIB),
                scratch_free: Some(30 * GIB),
                scratch_disk: Some(1),
                program_disk: Some(1),
                letters: vec!['D', 'E'],
                disks: vec![disk],
                ..Default::default()
            },
        )
    }
    #[test]
    fn protections_are_authoritative_even_in_dry_runs() {
        let (mut r, f) = valid();
        assert!(validate(&r, &f).is_empty());
        r.dry_run = true;
        let cases: &[fn(&mut Facts)] = &[
            |x: &mut Facts| x.admin = false,
            |x| x.disks[0].is_system_disk = true,
            |x| x.disks[0].is_boot_disk = true,
            |x| x.disks[0].has_pagefile = true,
            |x| x.disks[0].has_crashdump = true,
            |x| x.disks[0].protection_unknown = true,
            |x| x.disks[0].is_program_disk = true,
            |x| x.source_disk = Some(2),
            |x| x.source_valid = false,
            |x| x.source_disk = None,
            |x| x.program_disk = Some(2),
            |x| x.scratch_disk = Some(2),
            |x| x.scratch_free = Some(1),
            |x| x.used = Some(63 * GIB),
            |x| x.letters = vec!['E', 'E'],
            |x| x.disks[0].unique_id = "replaced".into(),
            |x| x.disks.push(x.disks[0].clone()),
            |x| x.disks.clear(),
            |x| x.used = Some(u64::MAX),
        ];
        for modify in cases {
            let mut f = valid().1;
            modify(&mut f);
            assert!(!validate(&r, &f).is_empty());
        }
        for bad in [
            "",
            "2",
            "WIPE DISK 3",
            "WIPE DISK 02",
            "wipe disk 2",
            "WIPE  DISK 2",
            "WIPE DISK 2\\0",
        ] {
            r.confirmation = bad.into();
            assert!(!validate(&r, &f).is_empty());
        }
        assert!(matches_confirmation(2, "  WIPE DISK 2\n"));
    }
    #[test]
    fn only_supported_internal_media_after_explicit_consent() {
        for bus in [
            "NVMe",
            "SATA",
            "RAID",
            "Virtual",
            "Unknown",
            "FileBackedVirtual",
        ] {
            let (mut r, mut f) = valid();
            f.disks[0].bus_type = bus.into();
            r.target = Some(f.disks[0].clone());
            assert!(!validate(&r, &f).is_empty());
            r.target_mode = Mode::InternalMigration;
            assert!(!validate(&r, &f).is_empty());
            r.options.allow_internal_target = true;
            assert_eq!(
                validate(&r, &f).is_empty(),
                matches!(bus, "NVMe" | "SATA" | "RAID")
            );
            f.disks[0].is_boot_disk = true;
            assert!(!validate(&r, &f).is_empty());
        }
    }
    #[test]
    fn source_and_capacity_boundaries() {
        let (mut r, mut f) = valid();
        r.source = Source::WimFile {
            path: "image.wim".into(),
            image_index: 1,
        };
        f.source_disk = Some(2);
        assert!(!validate(&r, &f).is_empty());
        assert_eq!(target_required(1), Some(4 * GIB + 1));
        assert_eq!(target_required(40 * GIB + 1), Some(44 * GIB + 2));
        assert_eq!(scratch_required(11), 7);
        assert_eq!(target_required(u64::MAX), None);
        assert!(!valid_label("x' ; clean"));
        assert!(valid_label("RMA-WIN"));
    }
}
