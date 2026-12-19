//! Only the controller opens a target. Edits stay on this page and only
//! completed measurements with matching settings can be copied.
use crate::{
    state::{Action, Job, Lang, State},
    theme::{self, AMBER, MUTED, RED, TEXT},
};
use diag_model::{
    BenchConfig, BenchDataPattern, BenchMode, BenchPreset, BenchProfileKind, BenchProgress,
    DiagnosticTag, DriveBenchmarkReport, DriveStorageReport, DriveVolume,
};
use eframe::egui::{self, Align, Button, Color32, ComboBox, Label, Layout, RichText, Ui, vec2};
use std::time::{Duration, Instant};

mod metrics;
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct BenchView {
    config: BenchConfig,
    identity: Option<Selection>,
    unit: metrics::Unit,
    single_run: bool,
    copied: Option<Instant>,
}

struct Selection {
    serial: String,
    model: String,
    capacity: u64,
    warning: bool,
}

fn volume_label(v: &DriveVolume) -> String {
    let used = v.total_bytes.saturating_sub(v.free_bytes) as f64;
    let total = v.total_bytes as f64;
    let gib = (1u64 << 30) as f64;
    format!(
        "{} · {:.0}% ({:.0} / {:.0} GiB)",
        v.root,
        100. * used / total.max(1.),
        used / gib,
        total / gib
    )
}

fn size_label(mib: u32) -> String {
    if mib < 1024 {
        format!("{mib} MiB")
    } else {
        format!("{} GiB", mib / 1024)
    }
}

fn write_budget(c: &BenchConfig, single: bool) -> String {
    if c.mode == BenchMode::ReadOnlyRaw {
        return "0 B".into();
    }
    let profiles = if single { 1 } else { c.preset.profiles().len() };
    // Include the full prefill, once per run.
    let mib = u64::from(c.test_size_mib) * (1 + u64::from(c.passes) * profiles as u64);
    if mib < 1024 {
        format!("{mib} MiB")
    } else {
        format!("{} GiB", mib as f64 / 1024.)
    }
}

// This preflight is a snapshot for the controls only. The worker always
// checks the selected device, mount and current free space again before I/O.
fn capacity_notice(
    c: &BenchConfig,
    d: &DriveStorageReport,
    mounts: &[DriveVolume],
    l: Lang,
) -> Option<String> {
    let mib = |bytes: u64| bytes >> 20;
    if c.mode == BenchMode::ReadOnlyRaw {
        return (d.capacity_bytes != 0 && c.size_bytes() > d.capacity_bytes).then(|| {
            format!(
                "{} {} MiB   ·   {} {} MiB",
                l.t("磁碟容量", "Disk capacity"),
                mib(d.capacity_bytes),
                l.t("測試範圍超出容量", "Test range exceeds disk"),
                c.test_size_mib
            )
        });
    }
    let volume = mounts
        .iter()
        .find(|v| Some(&v.root) == c.volume_root.as_ref())?;
    let required = c.required_free_bytes();
    (volume.free_bytes < required).then(|| {
        format!(
            "{}   ·   {} {} MiB   ·   {} {} MiB ({} {} MiB)",
            l.t("空間不足", "Low space"),
            l.t("可用", "Free"),
            mib(volume.free_bytes),
            l.t("需要", "Need"),
            mib(required),
            l.t("含預留", "incl. reserve"),
            mib(BenchConfig::WRITE_RESERVE_BYTES),
        )
    })
}

fn compatible(c: &BenchConfig, other: &BenchConfig) -> bool {
    c.drive_index == other.drive_index
        && c.mode == other.mode
        && c.preset == other.preset
        && c.passes == other.passes
        && c.test_size_mib == other.test_size_mib
        && (c.mode == BenchMode::ReadOnlyRaw
            || (c.volume_root == other.volume_root && c.data_pattern == other.data_pattern))
}

fn mode_label(mode: BenchMode, l: Lang) -> &'static str {
    match mode {
        BenchMode::ReadOnlyRaw => l.t("僅讀取 (零寫入)", "Read only (0 writes)"),
        BenchMode::ReadWrite => l.t("標準讀寫", "Read + write"),
    }
}

fn choice<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: &str,
    width: f32,
    selected: &mut T,
    options: &[T],
    label: impl Fn(T) -> String,
) {
    ComboBox::from_id_salt(id)
        .width(width)
        .truncate()
        .selected_text(label(*selected))
        .show_ui(ui, |ui| {
            for &opt in options {
                ui.selectable_value(selected, opt, label(opt));
            }
        });
}

impl BenchView {
    fn sync(&mut self, d: &DriveStorageReport, volumes: Option<&[DriveVolume]>) {
        let warning = d.tags.contains(&DiagnosticTag::MediaHealth);
        let changed = self.config.drive_index != d.device_index
            || self.identity.as_ref().is_none_or(|id| {
                id.serial != d.serial
                    || id.model != d.model
                    || id.capacity != d.capacity_bytes
                    || id.warning != warning
            });
        let Some(volumes) = volumes else {
            // A snapshot refresh temporarily hides the list. Preserve an
            // explicit read-only choice or selected mount until revalidation.
            if changed {
                self.identity = None;
                self.config.drive_index = d.device_index;
                self.config.mode = BenchMode::ReadOnlyRaw;
                self.config.volume_root = None;
            }
            return;
        };
        if changed {
            self.identity = Some(Selection {
                serial: d.serial.clone(),
                model: d.model.clone(),
                capacity: d.capacity_bytes,
                warning,
            });
            self.config.drive_index = d.device_index;
            self.config.mode = if warning || volumes.is_empty() {
                BenchMode::ReadOnlyRaw
            } else {
                BenchMode::ReadWrite
            };
            self.config.volume_root = volumes.first().map(|v| v.root.clone());
            self.copied = None;
        }
        if self.config.mode == BenchMode::ReadWrite
            && !volumes
                .iter()
                .any(|v| Some(&v.root) == self.config.volume_root.as_ref())
        {
            // A vanished mount must never silently redirect a pending write.
            self.config.mode = BenchMode::ReadOnlyRaw;
        }
        if self.config.mode == BenchMode::ReadOnlyRaw {
            self.config.volume_root = None;
        }
    }

    fn settings(&mut self, ui: &mut Ui, volumes: Option<&[DriveVolume]>, l: Lang) {
        let c = &mut self.config;
        let mounts = volumes.unwrap_or_default();
        ui.horizontal(|ui| {
            choice(ui, "bench.passes", 88., &mut c.passes, &[1, 3, 5], |n| {
                format!("{n} {}", l.t("次", "passes"))
            });
            choice(
                ui,
                "bench.size",
                98.,
                &mut c.test_size_mib,
                &[256, 1024, 4096, 8192],
                size_label,
            );
            ui.add_enabled_ui(!mounts.is_empty(), |ui| {
                choice(
                    ui,
                    "bench.mode",
                    166.,
                    &mut c.mode,
                    &[BenchMode::ReadOnlyRaw, BenchMode::ReadWrite],
                    |m| mode_label(m, l).into(),
                );
            });
            if volumes.is_none() {
                theme::label(ui, l.t("讀取分區中…", "Loading volumes…"));
            } else if c.mode == BenchMode::ReadOnlyRaw {
                c.volume_root = None;
                let label = format!("PhysicalDrive{} · RAW", c.drive_index);
                ui.add(Label::new(RichText::new(label).monospace().color(MUTED)).truncate());
            } else if let Some(first) = mounts.first() {
                let root = c.volume_root.get_or_insert_with(|| first.root.clone());
                let selected = mounts.iter().find(|v| v.root == *root).unwrap_or(first);
                ComboBox::from_id_salt("bench.volume")
                    .width(ui.available_width())
                    .truncate()
                    .selected_text(volume_label(selected))
                    .show_ui(ui, |ui| {
                        for volume in mounts {
                            ui.selectable_value(root, volume.root.clone(), volume_label(volume));
                        }
                    })
                    .response
                    .on_hover_text(format!(
                        "{} · {:.2} GiB {}",
                        volume_label(selected),
                        selected.free_bytes as f64 / (1u64 << 30) as f64,
                        l.t("可用", "free")
                    ));
            }
        });
    }

    fn options(&mut self, ui: &mut Ui, s: &State) {
        use BenchDataPattern::{RandomIncompressible, ZeroFill};
        use BenchPreset::{DefaultCdm8, RealWorld};
        let c = &mut self.config;
        let l = s.lang;
        ui.horizontal(|ui| {
            ui.add_enabled_ui(!s.busy(), |ui| {
                choice(
                    ui,
                    "bench.preset",
                    112.,
                    &mut c.preset,
                    &[DefaultCdm8, RealWorld],
                    |p| {
                        if p == RealWorld {
                            "RealWorld".into()
                        } else {
                            "Default".into()
                        }
                    },
                );
                ui.add_enabled_ui(c.mode == BenchMode::ReadWrite, |ui| {
                    choice(
                        ui,
                        "bench.pattern",
                        100.,
                        &mut c.data_pattern,
                        &[RandomIncompressible, ZeroFill],
                        |pattern| {
                            if c.mode == BenchMode::ReadOnlyRaw {
                                "RAW".into()
                            } else if pattern == ZeroFill {
                                "Zero".into()
                            } else {
                                "Random".into()
                            }
                        },
                    );
                });
            });
            if self.identity.as_ref().is_some_and(|id| id.warning) {
                ui.label(RichText::new("MediaHealth").size(12.).color(AMBER));
            } else if c.mode == BenchMode::ReadWrite {
                ui.label(
                    RichText::new(format!(
                        "{} {}",
                        l.t("總寫入", "Writes"),
                        write_budget(c, s.job == Some(Job::Benchmark) && self.single_run)
                    ))
                    .size(12.)
                    .color(MUTED),
                )
                .on_hover_text(format!(
                    "{} {}",
                    l.t("單列寫入", "One row writes"),
                    write_budget(c, true)
                ));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for unit in metrics::Unit::ALL.into_iter().rev() {
                    theme::tab_value(ui, &mut self.unit, unit, unit.label());
                }
            });
        });
    }

    pub(super) fn show(&mut self, ui: &mut Ui, s: &mut State, d: &DriveStorageReport) {
        let l = s.lang;
        let volumes = s
            .volumes
            .as_ref()
            .filter(|(index, _)| *index == d.device_index)
            .map(|(_, v)| v.as_slice());
        self.sync(d, volumes);
        let running = s.job == Some(Job::Benchmark);
        let editable = volumes.is_some() && !s.busy();
        let notice = |c: &BenchConfig| capacity_notice(c, d, volumes.unwrap_or_default(), l);
        let progress = s
            .bench_progress
            .as_deref()
            .filter(|p| running && p.drive_index == d.device_index);
        let mut action = None;
        let key_width = if ui.available_width() < 900. {
            108.
        } else {
            132.
        };
        ui.spacing_mut().item_spacing = vec2(6., 6.);
        ui.horizontal(|ui| {
            let caption = if running {
                l.t("停止", "Stop")
            } else if s.job == Some(Job::Scan) {
                l.t("掃描進行中", "Scanning")
            } else {
                l.t("全部測試", "All")
            };
            let button = Button::new(RichText::new(caption).size(14.).strong().color(if running {
                RED
            } else {
                theme::BG_CANVAS
            }))
            .min_size(vec2(key_width, 60.))
            .fill(if running {
                theme::BG_SUBTLE
            } else {
                theme::ACCENT
            })
            .stroke((1., if running { RED } else { theme::ACCENT_HOVER }));
            let all = ui.add_enabled(
                running || (editable && notice(&self.config).is_none()),
                button,
            );
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                ui.add_enabled_ui(editable, |ui| self.settings(ui, volumes, l));
                self.options(ui, s);
            });
            if all.clicked() {
                action = Some(if running {
                    Action::StopBenchmark
                } else {
                    Action::StartBenchmark(self.config.clone())
                });
            }
            if !running {
                all.on_hover_text(format!(
                    "{} · {} {}",
                    mode_label(self.config.mode, l),
                    l.t("寫入", "Writes"),
                    write_budget(&self.config, false)
                ));
            }
        });
        // Recheck after the selectors, including same-frame keyboard changes.
        let problem = editable.then(|| notice(&self.config)).flatten();
        let ready = editable && problem.is_none();
        if let Some(reason) = problem {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(reason).size(12.).color(AMBER));
                if self.config.mode == BenchMode::ReadWrite
                    && ui.button(l.t("更新分區", "Refresh volumes")).clicked()
                {
                    action = Some(Action::ListVolumes(d.device_index));
                }
            });
        }
        let last = s
            .bench_display
            .as_ref()
            .filter(|r| {
                !d.serial.trim().is_empty()
                    && r.drive_serial == d.serial
                    && r.drive_model == d.model
                    && compatible(&self.config, &r.config)
            })
            .or_else(|| {
                d.last_benchmark
                    .as_ref()
                    .filter(|r| compatible(&self.config, &r.config))
            });
        let matrix = metrics::Matrix {
            config: &self.config,
            unit: self.unit,
            last,
            progress,
            running,
            ready,
            key_width,
            lang: l,
        };
        if let Some(profile) = matrix.show(ui) {
            action = Some(Action::StartBenchmark(BenchConfig {
                single_profile: Some(profile),
                ..self.config.clone()
            }));
        }
        let available = last.filter(|r| !running && !r.profiles.is_empty());
        self.footer(ui, d, available, progress, l);
        if let Some(a) = action {
            if let Action::StartBenchmark(cfg) = &a {
                if !ready {
                    return;
                }
                self.single_run = cfg.single_profile.is_some();
            }
            self.copied = None;
            s.send(a);
        }
    }

    fn footer(
        &mut self,
        ui: &mut Ui,
        d: &DriveStorageReport,
        report: Option<&DriveBenchmarkReport>,
        live: Option<&BenchProgress>,
        l: Lang,
    ) {
        let start = live
            .and_then(|p| p.start_temp_c)
            .or_else(|| report.and_then(|r| r.start_temp_c));
        let peak = live
            .and_then(|p| p.peak_temp_c)
            .or_else(|| report.and_then(|r| r.peak_temp_c));
        let pauses = live
            .map(|p| p.thermal_paused_count)
            .or_else(|| report.map(|r| r.thermal_paused_count));
        let link = pcie(
            report
                .and_then(|r| r.pcie_link.as_ref())
                .or(d.pcie_link.as_ref()),
        );
        let capacity = if d.capacity_bytes >= 1_000_000_000_000 {
            format!("{:.2} TB", d.capacity_bytes as f64 / 1e12)
        } else {
            format!("{:.1} GB", d.capacity_bytes as f64 / 1e9)
        };
        let info = format!("{}  ·  {capacity}  ·  {link}", d.model);
        let current = if let Some(live) = live {
            live.temperature_c
                .map(|t| format!("{} {t} °C   ·   ", l.t("目前", "Now")))
        } else {
            d.nvme_smart
                .as_ref()
                .and_then(|m| m.temperature_c)
                .or_else(|| d.ata_smart.as_ref()?.temperature_c)
                .map(|t| format!("{} {t} °C   ·   ", l.t("快照", "Snapshot")))
        }
        .unwrap_or_default();
        let mut stats = format!(
            "{current}{} {} → {} °C   ·   {} {}   ·   {}",
            l.t("起始 / 峰值", "Start / peak"),
            super::value(start),
            super::value(peak),
            l.t("過熱暫停", "Pauses"),
            super::value(pauses),
            pattern(&self.config)
        );
        if live.is_none() && report.is_some_and(combined) {
            stats.insert_str(
                0,
                l.t(
                    "多次測試 · 最近環境   ",
                    "Multiple runs · latest conditions   ",
                ),
            );
        }
        if let Some(p) = live {
            if p.cooling {
                stats.push_str(l.t("   ·   降溫中", "   ·   Cooling"));
            } else if p.profile.is_none() && self.config.mode == BenchMode::ReadWrite {
                stats.push_str(l.t("   ·   預填中", "   ·   Prefill"));
            }
        }
        let copied = self
            .copied
            .is_some_and(|t| t.elapsed() < Duration::from_millis(1500));
        let label = if copied {
            l.t("已複製", "Copied")
        } else {
            l.t("複製結果", "Copy results")
        };
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - 132.).max(1.));
                ui.spacing_mut().item_spacing.y = 4.;
                ui.add(Label::new(RichText::new(&info).size(13.).color(TEXT)).truncate())
                    .on_hover_text(info);
                ui.horizontal(|ui| {
                    if live.is_some_and(|p| p.cooling) {
                        let (_, mark) = ui.allocate_space(vec2(6., 14.));
                        ui.painter().circle_filled(mark.center(), 3., AMBER);
                    }
                    ui.add(
                        Label::new(RichText::new(&stats).monospace().size(12.).color(MUTED))
                            .truncate(),
                    )
                    .on_hover_text(stats);
                });
            });
            if ui
                .add_enabled(
                    report.is_some(),
                    Button::new(label).min_size(vec2(122., 34.)),
                )
                .clicked()
                && let Some(r) = report
            {
                ui.ctx().copy_text(clipboard(r));
                self.copied = Some(Instant::now());
                ui.ctx().request_repaint_after(Duration::from_millis(1500));
            }
        });
    }
}

fn pcie(link: Option<&diag_model::PcieLinkInfo>) -> String {
    let Some(p) = link else {
        return "PCIe —".into();
    };
    format!(
        "PCIe Gen{} ×{} / Gen{} ×{}",
        super::value(p.current_gen),
        super::value(p.current_width),
        super::value(p.max_gen),
        super::value(p.max_width)
    )
}

fn pattern(c: &BenchConfig) -> &'static str {
    match (c.mode, c.data_pattern) {
        (BenchMode::ReadOnlyRaw, _) => "RAW",
        (_, BenchDataPattern::ZeroFill) => "Zero",
        _ => "Random",
    }
}

fn combined(report: &DriveBenchmarkReport) -> bool {
    report.config.single_profile.is_some() && report.profiles.len() > 1
}

fn clipboard(r: &DriveBenchmarkReport) -> String {
    use std::fmt::Write;
    let c = &r.config;
    let mut out = format!(
        "pc-diag  ·  {}  ·  {}\r\n{}  ·  {} MiB × {}  ·  {}  ·  PhysicalDrive{}\r\n",
        r.drive_model.replace(char::is_control, " "),
        pcie(r.pcie_link.as_ref()),
        if c.mode == BenchMode::ReadOnlyRaw {
            "Read only"
        } else {
            "Read + write"
        },
        c.test_size_mib,
        c.passes,
        pattern(c),
        c.drive_index
    );
    if combined(r) {
        out.push_str("Multiple runs. Temperature and pauses refer to the last run.\r\n");
    }
    let _ = write!(
        out,
        "Temp: {} -> {} °C  ·  Pauses: {}\r\n",
        super::value(r.start_temp_c),
        super::value(r.peak_temp_c),
        r.thermal_paused_count
    );
    for (write, title) in [(false, "Read"), (true, "Write")] {
        let _ = write!(out, "\r\n[{title}]\r\n");
        for kind in c.preset.profiles() {
            let Some(row) = r.profiles.iter().find(|r| r.profile == *kind) else {
                continue;
            };
            let metric = if !write {
                row.read.as_ref()
            } else if c.mode == BenchMode::ReadWrite {
                row.write.as_ref()
            } else {
                None
            };
            let _ = write!(out, "{:<16} ", kind.label());
            if let Some(m) = metric {
                let _ = write!(
                    out,
                    "{:>10.2} MB/s  [{:>9.0} IOPS]  Avg {:.2} μs  P99 {:.2} μs  T{}\r\n",
                    m.mb_per_sec, m.iops, m.latency_avg_us, m.latency_p99_us, row.actual_threads
                );
            } else {
                out.push_str("—\r\n");
            }
        }
    }
    out
}
