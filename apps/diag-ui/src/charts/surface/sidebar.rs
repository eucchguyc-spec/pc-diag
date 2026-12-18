use super::*;
use CellGrade::*;

const GRADES: [CellGrade; 9] = [
    Excellent,
    Good,
    Normal,
    Poor,
    Severe,
    Damaged,
    Suspect,
    SkippedUnallocated,
    Unscanned,
];

fn threshold(g: CellGrade, ms: [f64; 4], l: Lang) -> String {
    match g {
        Excellent => format!("<{:.0}", ms[0]),
        Good => format!("{}–{}", ms[0], ms[1]),
        Normal => format!("{}–{}", ms[1], ms[2]),
        Poor => format!("{}–{}", ms[2], ms[3]),
        Severe => format!("≥{}", ms[3]),
        Damaged => l.t("讀取失敗", "Error").into(),
        Suspect => l.t("複驗", "Retry").into(),
        _ => "—".into(),
    }
}

fn line(
    ui: &mut Ui,
    label: &str,
    range: &str,
    count: &str,
    percent: &str,
    grade: Option<CellGrade>,
    selected: bool,
) -> egui::Response {
    let width = ui.available_width();
    let (r, response) = ui.allocate_exact_size(
        vec2(width, 24.),
        if grade.is_some() {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let p = ui.painter_at(r);
    let y = r.center().y;
    theme::row(
        ui,
        r,
        grade.is_some() && (response.hovered() || response.has_focus()),
        selected,
    );
    if let Some(g) = grade {
        let mark = pos2(r.left() + 8., y);
        p.circle_filled(mark, 3., color(g));
        if selected || matches!(g, SkippedUnallocated | Unscanned) {
            p.circle_stroke(mark, 4., (1., if selected { TEXT } else { MUTED }));
        }
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                ui.is_enabled(),
                selected,
                format!("{label} {count} {percent}"),
            )
        });
    }
    let title = Rect::from_min_max(
        pos2(r.left() + 18., r.top()),
        pos2(r.left() + width * 0.33, r.bottom()),
    );
    fitted(
        &p,
        title,
        label,
        FontId::proportional(12.),
        if selected { TEXT } else { MUTED },
    );
    let mono = FontId::monospace(theme::DATA_SIZE);
    let count_color = if count == "0" {
        theme::TEXT_MUTED
    } else if grade.is_some() {
        TEXT
    } else {
        MUTED
    };
    for (x, text, c) in [
        (0.55, range, MUTED),
        (0.76, count, count_color),
        (0.99, percent, MUTED),
    ] {
        p.text(
            pos2(r.left() + x * width, y),
            Align2::RIGHT_CENTER,
            text,
            mono.clone(),
            c,
        );
    }
    response
}

pub(super) fn show(
    ui: &mut Ui,
    map: &SurfaceMap,
    index: &Index,
    view: &mut grid::View,
    l: Lang,
    height: f32,
) {
    let start = ui.cursor().top();
    ui.spacing_mut().item_spacing.y = 1.;
    let limits = thresholds(map.media_kind);
    line(
        ui,
        l.t("等級", "Grade"),
        "ms",
        l.t("格數", "Cells"),
        "%",
        None,
        false,
    )
    .on_hover_text(l.t(
        "絕對門檻。相對延遲亦參與分級。",
        "Absolute limits. Relative latency also affects grades.",
    ));
    for grade in GRADES {
        let n = index.counts[grade as usize];
        let bit = 1 << grade as u8;
        let selected = view.filter & bit != 0;
        if n == 0 && !selected && matches!(grade, Suspect | SkippedUnallocated) {
            continue;
        }
        let ratio = 100. * n as f64 / map.cells.len() as f64;
        let label = name(l, grade);
        let limit = threshold(grade, limits, l);
        let pct = if n > 0 && ratio < 0.01 {
            "<0.01%".into()
        } else {
            format!("{ratio:.2}%")
        };
        let response = line(
            ui,
            label,
            &limit,
            &n.to_string(),
            &pct,
            Some(grade),
            selected,
        );
        if response.clicked() {
            view.filter ^= bit;
        }
        response.on_hover_text(format!(
            "{label}   {limit}   ·   {n} / {}   ·   {ratio:.4}%",
            map.cells.len()
        ));
    }
    theme::group_gap(ui);
    let total = index.abnormal_count();
    ui.horizontal(|ui| {
        subheading(ui, l.t("異常區塊", "Abnormal cells"));
        let count = if total > LIST_LIMIT {
            format!("{LIST_LIMIT} / {total}")
        } else {
            total.to_string()
        };
        ui.label(
            egui::RichText::new(count)
                .monospace()
                .size(theme::DATA_SIZE)
                .color(if total == 0 { theme::TEXT_MUTED } else { AMBER }),
        );
    });
    if total == 0 {
        theme::label(ui, l.t("未發現異常區塊", "No abnormal cells"));
        return;
    }
    let available = (start + height - ui.cursor().top()).max(52.);
    egui::ScrollArea::vertical()
        .id_salt(("surface.alerts", map.drive_index))
        .auto_shrink([false, true])
        .max_height(available)
        .show_rows(ui, 24., index.abnormal.len(), |ui, rows| {
            for &i in &index.abnormal[rows] {
                let c = &map.cells[i];
                let (r, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 24.), Sense::click());
                let p = ui.painter_at(r);
                theme::row(ui, r, response.hovered() || response.has_focus(), false);
                p.circle_filled(pos2(r.left() + 4., r.center().y), 3., color(c.grade));
                let offset = grid::gb(map, c.first_lba);
                let duration = milliseconds(c.max_read_ms);
                let data = format!("#{i} · {offset:.2} GB · {duration}");
                let body = Rect::from_min_max(r.min + vec2(11., 0.), r.max - vec2(18., 0.));
                fitted(&p, body, &data, FontId::monospace(theme::DATA_SIZE), TEXT);
                let mid = pos2(r.right() - 10., r.center().y);
                if c.reverified {
                    let corner = mid + vec2(-1., 3.);
                    p.line_segment([mid - vec2(4., 0.), corner], (1.5, MUTED));
                    p.line_segment([corner, mid + vec2(5., -3.)], (1.5, MUTED));
                } else {
                    p.hline(mid.x - 3. ..=mid.x + 3., mid.y, (1., MUTED));
                }
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &data)
                });
                if response.clicked() {
                    view.locate(i, ui);
                }
                let verify = if c.reverified {
                    l.t("已複驗", "Rechecked")
                } else {
                    l.t("無複驗記錄", "No verification record")
                };
                response.on_hover_text(format!("{} · {verify}\n{data}", name(l, c.grade)));
            }
        });
}
