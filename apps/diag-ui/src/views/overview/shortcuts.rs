//! Navigation-only summaries. Live PnP and CPU evidence take precedence over
//! snapshot copies; reading this view never starts sampling or a test.
use super::*;
use diag_model::{CoreHealthVerdict, CpuDegradationReport, DevicesDriversReport, HardwareNodeKind};

#[derive(Default)]
pub(super) struct Processor {
    name: String,
    cores: usize,
}

impl Processor {
    pub(super) fn from_snapshot(snapshot: &SystemSnapshot) -> Self {
        let Some(cpu) = snapshot
            .sensor_tree
            .as_ref()
            .and_then(|tree| tree.nodes.iter().find(|n| n.kind == HardwareNodeKind::Cpu))
        else {
            return Self::default();
        };
        // Clock, load and thermal groups can all contain the same core;
        // only the physical load slots describe CPU topology in user mode.
        let cores = cpu
            .groups
            .iter()
            .flat_map(|g| &g.rows)
            .filter_map(|r| r.id.strip_prefix("cpu.load.core.")?.parse::<usize>().ok())
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        Self {
            name: cpu.name.clone(),
            cores,
        }
    }
}

pub(super) fn inventory<'a>(
    snapshot: &'a SystemSnapshot,
    s: &'a State,
) -> Option<&'a DevicesDriversReport> {
    s.devices
        .report
        .as_deref()
        .or(snapshot.devices_drivers.as_ref())
}

fn previous<'a>(snapshot: &'a SystemSnapshot, s: &'a State) -> Option<&'a CpuDegradationReport> {
    s.cpu
        .report
        .as_deref()
        .or(snapshot.last_cpu_degradation.as_ref())
}

pub(super) fn cpu_result(s: &mut State, snapshot: &SystemSnapshot) {
    if s.job == Some(Job::CpuDiag) {
        return;
    }
    if s.cpu.report.is_none()
        && let Some(report) = &snapshot.last_cpu_degradation
    {
        s.cpu.report = Some(Box::new(report.clone()));
    }
    s.cpu.show_result = s.cpu.report.is_some();
}

pub(super) fn superseded(tag: Tag, report: Option<&DevicesDriversReport>) -> bool {
    tag == Tag::DeviceProblemCode && report.is_some_and(|r| r.inventory_complete)
}
pub(super) fn alerts(
    base: &[(Page, Tag, Color32)],
    snapshot: &SystemSnapshot,
    s: &State,
) -> Vec<(Page, Tag, Color32)> {
    let devices = inventory(snapshot, s);
    let mut flags: Vec<_> = base
        .iter()
        .copied()
        .filter(|&(p, t, _)| p != Page::Platform || !superseded(t, devices))
        .collect();
    if let Some(r) = devices {
        for &tag in &r.tags {
            flags.push((
                Page::Devices,
                tag,
                if tag == Tag::DeviceProblemCode {
                    RED
                } else {
                    AMBER
                },
            ));
        }
    }
    let cpu = if s.job == Some(Job::CpuDiag) {
        s.cpu.progress.as_ref().map(|p| &p.report)
    } else {
        previous(snapshot, s)
    };
    if let Some(r) = cpu {
        for &tag in &r.tags {
            flags.push((
                Page::CpuDiag,
                tag,
                if matches!(
                    tag,
                    Tag::CpuComputationError | Tag::CpuThermalLimit | Tag::WheaHardwareError
                ) {
                    RED
                } else {
                    AMBER
                },
            ));
        }
    }
    if let Some(r) = &s.recording {
        for (&tag, &n) in &r.summary.tag_counts {
            if n > 0 {
                flags.push((Page::Session, tag, AMBER));
            }
        }
    }
    for (page, tag, tint) in &mut flags {
        if *page == Page::Storage && *tag == Tag::MediaHealth {
            *tint = RED;
        }
    }
    flags.sort_by_key(|(_, _, c)| {
        if *c == RED {
            0
        } else if *c == AMBER {
            1
        } else {
            2
        }
    });
    flags
}

pub(super) fn tag_label(l: Lang, page: Page, tag: Tag) -> String {
    let source = match page {
        Page::Events => l.t("事件", "Event"),
        Page::Storage => l.t("儲存", "Disk"),
        Page::CpuDiag => "CPU",
        Page::Platform => l.t("平台", "Platform"),
        Page::Devices => "PnP",
        Page::Session => "FPS",
        Page::Gpu => "GPU",
        _ => "System",
    };
    let label = tag_text(l, tag);
    format!("{source} · {label}")
}

fn cpu_state(
    l: Lang,
    report: Option<&CpuDegradationReport>,
    running: bool,
) -> (&'static str, Color32) {
    if running {
        return (l.t("檢測中", "Running"), BLUE);
    }
    let Some(r) = report else {
        return (l.t("尚未檢測", "Not tested"), MUTED);
    };
    if !r.anomalies.is_empty()
        || r.core_results
            .iter()
            .any(|c| c.verdict == CoreHealthVerdict::Fail)
    {
        (l.t("上次發現異常", "Last run flagged"), RED)
    } else if r.stop_reason == "PackageTemperatureLimit" {
        (l.t("達溫度上限", "Thermal limit"), RED)
    } else if r.stop_reason == "Cancelled" {
        (l.t("上次已停止", "Last run stopped"), AMBER)
    } else if r.overall_passed && r.whea_available && r.completed_loops > 0 {
        (l.t("上次檢測通過", "Last run passed"), GREEN)
    } else {
        (l.t("未完成驗證", "Inconclusive"), AMBER)
    }
}

fn device_state(l: Lang, devices: Option<&DevicesDriversReport>) -> (String, Color32) {
    let Some(d) = devices else {
        return (l.t("尚無資料", "Unavailable").into(), MUTED);
    };
    let bad = d.problem_device_count;
    let usb = d.usb_error_count;
    if bad > 0 || usb > 0 {
        (
            format!("{} {bad}   ·   USB {usb}", l.t("問題", "Problems")),
            if bad > 0 { RED } else { AMBER },
        )
    } else if !d.inventory_complete || !d.warnings.is_empty() || d.total_devices == 0 {
        (l.t("資料不完整", "Partial inventory").into(), AMBER)
    } else {
        (
            format!(
                "{} {}   ·   USB {}",
                d.total_devices,
                l.t("節點", "nodes"),
                d.usb_device_count
            ),
            TEXT,
        )
    }
}

pub(super) fn show(ui: &mut Ui, s: &mut State, snapshot: &SystemSnapshot, cpu: &Processor) {
    let l = s.lang;
    let map = s
        .cpu
        .info
        .as_ref()
        .map(|i| &i.0)
        .or_else(|| previous(snapshot, s).map(|r| &r.topology));
    let name = if cpu.name.is_empty() || cpu.name == "CPU" {
        map.map_or("CPU", |m| m.processor_name.as_str())
    } else {
        &cpu.name
    };
    let cores = map.map_or(cpu.cores, |m| m.cores.len());
    let title = if cores > 0 {
        format!(
            "{}  ·  {} {}",
            l.t("硬體監控", "Sensors"),
            cores,
            l.t("實體核心", "cores")
        )
    } else {
        l.t("硬體監控", "Sensors").into()
    };
    let (verdict, color) = cpu_state(l, previous(snapshot, s), s.job == Some(Job::CpuDiag));
    let (summary, device_color) = device_state(l, inventory(snapshot, s));
    let items = [
        (Page::Sensors, title.as_str(), name, TEXT),
        (
            Page::CpuDiag,
            l.t("CPU 縮缸檢測", "CPU stability"),
            verdict,
            color,
        ),
        (
            Page::Devices,
            l.t("裝置與驅動", "Devices & drivers"),
            summary.as_str(),
            device_color,
        ),
    ];
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 68.), Sense::hover());
    ui.painter().rect_filled(r, 9., theme::CARD);
    ui.painter()
        .rect_stroke(r, 9., (1., BORDER), egui::StrokeKind::Inside);
    let mut clicked = None;
    let cols = [0., 0.44, 0.69, 1.0];
    for (i, (page, label, value, tint)) in items.into_iter().enumerate() {
        let slot = Rect::from_min_max(
            pos2(r.left() + r.width() * cols[i], r.top()),
            pos2(r.left() + r.width() * cols[i + 1], r.bottom()),
        );
        let response = ui
            .interact(
                slot.shrink(2.),
                ui.id().with(("overview", page)),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            clicked = Some(page);
        }
        let p = ui.painter();
        let hot = response.hovered() || response.has_focus();
        if hot {
            p.rect_filled(slot.shrink(3.), 6., HOVER);
        }
        if i != 0 {
            p.vline(
                slot.left(),
                slot.top() + 12. ..=slot.bottom() - 12.,
                (1., BORDER),
            );
        }
        let icon = Rect::from_center_size(slot.left_center() + vec2(22., 0.), vec2(20., 20.));
        theme::glyph(
            p,
            icon,
            theme::Glyph::Page(page),
            if tint == RED || tint == AMBER {
                tint
            } else {
                BLUE
            },
        );
        let end = slot.right() - 15.;
        p.line_segment(
            [
                pos2(end - 3., slot.center().y - 4.),
                pos2(end + 1., slot.center().y),
            ],
            (1.5, if hot { BLUE } else { MUTED }),
        );
        p.line_segment(
            [
                pos2(end + 1., slot.center().y),
                pos2(end - 3., slot.center().y + 4.),
            ],
            (1.5, if hot { BLUE } else { MUTED }),
        );
        let left = slot.left() + 40.;
        for (txt, size, offset, fg) in [(label, 12.5, -11., MUTED), (value, 14., 10., tint)] {
            let mut job = egui::text::LayoutJob::simple_singleline(
                txt.into(),
                FontId::proportional(size),
                fg,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width((end - left - 10.).max(1.));
            let text = p.layout_job(job);
            p.galley(
                pos2(left, slot.center().y + offset - text.size().y / 2.),
                text,
                fg,
            );
        }
        response.on_hover_text(format!("{label}   ·   {value}"));
    }
    if let Some(page) = clicked {
        if page == Page::CpuDiag {
            cpu_result(s, snapshot);
        }
        s.send(Action::Go(page, None));
    }
}
