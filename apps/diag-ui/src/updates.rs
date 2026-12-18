//! The modal only renders status from the controller. It never reads the
//! network, writes settings or decides whether downloaded bytes are trusted.
use crate::{
    sensors::CYAN,
    state::{Action, Lang, State},
    theme::{self, AMBER, BLUE, GREEN, HOVER, MUTED, RED, TEXT},
};
use diag_model::{UpdateManifest, UpdateState};
use eframe::egui::{
    self, Align, Color32, Context, FontId, Layout, Rect, RichText, Sense, StrokeKind, Ui, pos2,
    vec2,
};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Intent {
    Check { manual: bool },
    Install,
    Skip,
}

#[derive(Default)]
pub(crate) struct Panel {
    pub visible: bool,
    pub releases: Option<String>,
    status: UpdateState,
    running: Option<Intent>,
    transfer: Option<Instant>,
    // Retain the verified offer for release notes while streaming an asset.
    details: Option<UpdateManifest>,
}

impl Panel {
    pub fn installing(&self) -> bool {
        self.running == Some(Intent::Install)
    }

    pub fn writing(&self) -> bool {
        matches!(self.running, Some(Intent::Install | Intent::Skip))
    }

    pub fn offered(&self) -> Option<&UpdateManifest> {
        match &self.status {
            UpdateState::UpdateAvailable { manifest } => Some(manifest),
            _ => None,
        }
    }

    fn manifest(&self) -> Option<&UpdateManifest> {
        match &self.status {
            UpdateState::UpdateAvailable { manifest }
            | UpdateState::ReadOnlyLocation { manifest, .. } => Some(manifest),
            UpdateState::Downloading { version, .. }
            | UpdateState::Verifying { version }
            | UpdateState::ReadyToRestart { version } => {
                self.details.as_ref().filter(|m| m.version == *version)
            }
            _ => None,
        }
    }

    pub fn begin(&mut self, intent: Intent) {
        self.running = Some(intent);
        self.transfer = None;
        if matches!(intent, Intent::Check { .. }) {
            self.accept(UpdateState::Checking);
        }
    }

    pub fn accept(&mut self, status: UpdateState) {
        if matches!(&status, UpdateState::Downloading { .. }) {
            self.transfer.get_or_insert_with(Instant::now);
        }
        if self.installing()
            && self.details.is_none()
            && let UpdateState::UpdateAvailable { manifest } = &self.status
        {
            self.details = Some(manifest.clone());
        }
        self.status = status;
    }

    pub fn fail(&mut self, message: String) {
        self.accept(UpdateState::Failed { message });
    }

    pub fn finish(&mut self) -> bool {
        let installing = self.installing();
        self.running = None;
        self.transfer = None;
        self.details = None;
        if matches!(
            self.status,
            UpdateState::Checking | UpdateState::Downloading { .. } | UpdateState::Verifying { .. }
        ) {
            self.fail("Update:WorkerStopped".into());
        }
        installing && matches!(self.status, UpdateState::ReadyToRestart { .. })
    }
}

fn header_button(ui: &mut Ui, rect: Rect, label: &str, tip: &str, badge: bool) -> bool {
    let key = if badge {
        "update-offer"
    } else {
        "update-version"
    };
    let response = ui
        .interact(rect, ui.id().with(key), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tip));
    let p = ui.painter_at(rect);
    let active = response.hovered() || response.has_focus();
    let tint = if badge {
        CYAN
    } else if active {
        TEXT
    } else {
        MUTED
    };
    if badge {
        p.rect_filled(
            rect,
            6.,
            CYAN.gamma_multiply(if active { 0.18 } else { 0.1 }),
        );
        p.rect_stroke(rect, 6., (1., CYAN.gamma_multiply(0.4)), StrokeKind::Inside);
    } else if active {
        p.rect_filled(rect, 6., HOVER);
    }
    crate::shell::focus(ui, &response);
    let mut layout =
        egui::text::LayoutJob::simple_singleline(label.to_owned(), FontId::monospace(12.5), tint);
    layout.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 10.);
    let galley = p.layout_job(layout);
    p.galley(rect.center() - galley.size() * 0.5, galley, tint);
    response.on_hover_text(tip).clicked()
}

pub(crate) fn toolbar(ui: &mut Ui, s: &mut State, right: &mut f32, y: f32) {
    let lang = s.lang;
    let mut slot = |w: f32| {
        let r = Rect::from_center_size(pos2(*right - w / 2., y), vec2(w, 31.));
        *right = r.left() - 7.;
        r
    };
    let version = concat!("v", env!("CARGO_PKG_VERSION"));
    let manual = header_button(
        ui,
        slot(59.),
        version,
        lang.t("檢查軟件更新", "Check for software updates"),
        false,
    );
    let mut open = manual;
    if let UpdateState::UpdateAvailable { manifest }
    | UpdateState::ReadOnlyLocation { manifest, .. } = &s.updates.status
    {
        let label = format!("{} v{}", lang.t("可更新", "Update"), manifest.version);
        let size = ui
            .painter()
            .layout_no_wrap(label.clone(), FontId::monospace(12.5), CYAN)
            .size();
        open |= header_button(ui, slot((size.x + 18.).min(148.)), &label, &label, true);
    } else if matches!(s.updates.status, UpdateState::Checking) {
        let r = slot(16.);
        ui.place(r, egui::Spinner::new().size(14.).color(BLUE));
    }
    if open && s.picker.is_none() {
        s.updates.visible = true;
        if manual && s.updates.running.is_none() {
            s.send(Action::Update(Intent::Check { manual: true }));
        }
    }
}

fn release_notes(ui: &mut Ui, l: Lang, m: &UpdateManifest, screen_height: f32) {
    ui.horizontal(|ui| {
        theme::mono(ui, concat!("v", env!("CARGO_PKG_VERSION")));
        ui.label(RichText::new("→").color(MUTED));
        ui.label(
            RichText::new(format!("v{}", m.version))
                .monospace()
                .strong()
                .color(CYAN)
                .size(19.),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            theme::badge(
                ui,
                l.t("Ed25519 簽章已驗證", "Ed25519 signature verified"),
                GREEN,
            );
        });
    });
    ui.horizontal(|ui| {
        theme::mono(ui, &format!("{:.2} MB", m.size_bytes as f64 / 1_000_000.));
        theme::label(
            ui,
            &format!("·  {} UTC", m.published_at_utc.format("%Y-%m-%d %H:%M")),
        );
    });
    theme::label(ui, l.t("版本說明", "Release notes"));
    egui::Frame::new()
        .fill(theme::BG)
        .inner_margin(11)
        .corner_radius(6)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Release notes are text only. They cannot cause remote image loads,
            // register executable links or override the validated Releases URL.
            egui::ScrollArea::vertical()
                .id_salt(("update-notes", &m.version))
                .max_height((screen_height - 430.).clamp(65., 170.))
                .show(ui, |ui| {
                    let notes = m.notes_markdown.trim();
                    ui.add(
                        egui::Label::new(if notes.is_empty() { "—" } else { notes })
                            .wrap()
                            .selectable(true),
                    );
                });
        });
    ui.label(RichText::new(l.t(
        "保留 config.toml、reports/、snapshots/、logs/。若有 drivers/pawnio/，會先卸載本程式管理的服務再覆寫。共用服務使用本機副本時會中止更新。",
        "Keeps config.toml, reports/, snapshots/ and logs/. Bundled drivers/pawnio/ files replace local copies after our managed service stops. A shared service using those files blocks installation."
    )).color(MUTED).size(13.));
}

fn progress(downloaded: u64, total: u64, seconds: f64) -> (f32, String) {
    let fraction = if total > 0 {
        downloaded.min(total) as f64 / total as f64
    } else {
        0.
    };
    let rate = if seconds >= 0.1 {
        downloaded as f64 / seconds / 1_000_000.
    } else {
        0.
    };
    (
        fraction as f32,
        format!(
            "{:.0}%  ·  {:.2} / {:.2} MB  ·  {:.2} MB/s",
            fraction * 100.,
            downloaded as f64 / 1_000_000.,
            total as f64 / 1_000_000.,
            rate
        ),
    )
}

fn explanation(l: Lang, message: &str) -> Option<&'static str> {
    [
        (
            "AbortSharedInUse",
            "共用 PawnIO 服務正在使用本機副本。請先關閉相關監控軟件，再重試。",
            "Close the external monitor using this PawnIO copy, then retry.",
        ),
        (
            "UpdatePublicKeyNotBound",
            "此版本未綁定發佈公鑰，無法驗證更新。",
            "No release verification key is embedded in this build.",
        ),
        (
            "UpdateRepositoryNotConfigured",
            "尚未設定 GitHub 發佈倉庫。",
            "No GitHub release repository is configured.",
        ),
        (
            "UpdateDisabled",
            "已在 config.toml 停用更新。",
            "Updates are disabled in config.toml.",
        ),
        (
            "UpdateNetworkUnavailable",
            "暫時無法連線至 GitHub Releases。",
            "GitHub Releases is temporarily unreachable.",
        ),
        (
            "UpdateSignatureInvalid",
            "Ed25519 簽章不符，已停止更新。",
            "Invalid Ed25519 signature. Update stopped.",
        ),
        (
            "UpdateAssetHashMismatch",
            "SHA-256 不符，已停止更新。",
            "SHA-256 mismatch. Update stopped.",
        ),
        (
            "UpdateReleaseChanged",
            "發佈內容已變更，請重新檢查。",
            "Release changed. Check again before installing.",
        ),
        ("UpdateCancelled", "更新已取消。", "Update cancelled."),
        (
            "UpdateRequiresManualInstall",
            "請由 GitHub Releases 下載並手動更新。",
            "Download the new version from GitHub Releases.",
        ),
        (
            "UpdateReadOnlyLocation",
            "此位置無法寫入。請手動下載。",
            "Location is not writable. Download manually.",
        ),
    ]
    .into_iter()
    .find_map(|(code, zh, en)| message.contains(code).then(|| l.t(zh, en)))
}

fn status(ui: &mut Ui, l: Lang, panel: &Panel, install_allowed: bool) {
    use UpdateState::*;
    match &panel.status {
        Checking | Idle => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(l.t("檢查更新中…", "Checking for updates…"));
            });
        }
        UpToDate { checked_at_utc } => {
            ui.colored_label(GREEN, l.t("已是最新版本", "Up to date"));
            theme::mono(
                ui,
                &format!(
                    "v{}  ·  {} UTC",
                    env!("CARGO_PKG_VERSION"),
                    checked_at_utc.format("%Y-%m-%d %H:%M")
                ),
            );
        }
        UpdateAvailable { .. } if panel.installing() => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(l.t("重新核對已簽署版本…", "Rechecking the signed release…"));
            });
        }
        UpdateAvailable { .. } if !install_allowed => {
            ui.colored_label(
                AMBER,
                l.t(
                    "待目前工作完成後即可更新。",
                    "Finish the current task before installing.",
                ),
            );
        }
        UpdateAvailable { .. } => {}
        Downloading {
            downloaded_bytes,
            total_bytes,
            ..
        } => {
            let seconds = panel.transfer.map_or(0., |t| t.elapsed().as_secs_f64());
            let (fraction, text) = progress(*downloaded_bytes, *total_bytes, seconds);
            theme::mono(ui, &text);
            ui.add(
                egui::ProgressBar::new(fraction)
                    .fill(CYAN)
                    .desired_height(7.),
            );
        }
        Verifying { .. } => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(l.t("驗證 SHA-256 中…", "Verifying SHA-256…"));
            });
        }
        ReadyToRestart { version } => {
            ui.colored_label(
                GREEN,
                format!("v{version}  ·  {}", l.t("準備重新啟動", "Restarting")),
            );
        }
        ReadOnlyLocation { reason, .. } => {
            ui.colored_label(
                AMBER,
                l.t(
                    "安裝位置唯讀，請到 GitHub Releases 下載。",
                    "Read-only location. Download from GitHub Releases.",
                ),
            );
            theme::label(ui, reason);
        }
        Skipped { version } => {
            ui.label(format!("{} v{version}", l.t("已跳過", "Skipped")));
        }
        Failed { message } => {
            ui.colored_label(RED, l.t("更新未完成", "Update unsuccessful"));
            if let Some(note) = explanation(l, message) {
                ui.label(note);
            }
            egui::ScrollArea::vertical()
                .id_salt("update-error")
                .max_height(84.)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(message).monospace().color(MUTED))
                            .wrap()
                            .selectable(true),
                    );
                });
        }
    }
}

pub(crate) fn modal(ctx: &Context, s: &mut State, install_allowed: bool, can_save: bool) {
    let p = &s.updates;
    if !p.visible {
        return;
    }
    let l = s.lang;
    let locked = p.writing() || matches!(p.status, UpdateState::ReadyToRestart { .. });
    let mut close = false;
    let mut selected = None;
    let mut rules_action = None;
    let id = egui::Id::new("update-details");
    let dialog = egui::Modal::new(id)
        .area(egui::Modal::default_area(id).fade_in(false))
        .frame(theme::card().inner_margin(20.))
        .backdrop_color(Color32::from_black_alpha(155))
        .show(ctx, |ui| {
            let size = ctx.content_rect().size();
            ui.set_width((size.x - 90.).clamp(400., 570.));
            ui.spacing_mut().item_spacing.y = 12.;
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(l.t("軟件更新", "Software update"))
                        .size(20.)
                        .strong(),
                );
                if !locked {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        close = ui.button(l.t("關閉  Esc", "Close  Esc")).clicked();
                    });
                }
            });
            if !locked {
                rules_action = crate::rules::controls(ui, l, &s.rules, can_save);
            }
            if let Some(m) = p.manifest() {
                release_notes(ui, l, m, size.y - if locked { 0. } else { 62. });
            }
            status(ui, l, p, install_allowed);
            if !locked {
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if let Some(url) = &p.releases {
                        let title = l.t("前往 GitHub Releases", "Open GitHub Releases");
                        let response = if matches!(p.status, UpdateState::ReadOnlyLocation { .. }) {
                            theme::primary(ui, title)
                        } else {
                            ui.button(title)
                        };
                        if response.on_hover_text(url).clicked() {
                            ctx.open_url(egui::OpenUrl::new_tab(url));
                        }
                    }
                    if p.running.is_none() {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if p.offered().is_some() {
                                if ui
                                    .add_enabled_ui(install_allowed, |ui| {
                                        theme::primary(
                                            ui,
                                            l.t("立即下載並重開更新", "Download and restart"),
                                        )
                                    })
                                    .inner
                                    .clicked()
                                {
                                    selected = Some(Intent::Install);
                                }
                                if ui
                                    .add_enabled(
                                        can_save,
                                        egui::Button::new(l.t("跳過此版本", "Skip version")),
                                    )
                                    .clicked()
                                {
                                    selected = Some(Intent::Skip);
                                }
                            } else if !matches!(p.status, UpdateState::ReadOnlyLocation { .. })
                                && ui.button(l.t("重新檢查", "Check again")).clicked()
                            {
                                selected = Some(Intent::Check { manual: true });
                            }
                        });
                    }
                });
            }
        });
    if !locked && (close || dialog.should_close()) {
        s.updates.visible = false;
    } else if let Some(intent) = selected {
        s.send(Action::Update(intent));
    } else if let Some(action) = rules_action {
        s.send(action);
    }
}

#[cfg(any(test, debug_assertions))]
pub(crate) fn fixture(s: &mut State, index: usize) {
    let lang = s.lang;
    let m=UpdateManifest{
        schema_version:1,
        version:"0.9.1".into(),
        channel:"stable".into(),
        published_at_utc:"2026-12-18T02:30:00Z".parse().unwrap_or_default(),
        size_bytes:12_800_000,
        notes_markdown:lang.t(
            "• 改善 FPS 視窗選擇器的縮圖更新。\n• 加強磁碟掃描中斷後的復原檢查。\n• 顯示共用感測器服務的使用狀態。",
            "• Improve FPS window preview refresh.\n• Validate disk scan recovery after interruptions.\n• Show the status of shared sensor services."
        ).into(),
        ..Default::default()
    };
    let p = &mut s.updates;
    *p = Panel {
        visible: index != 0,
        releases: Some("https://github.com/".into()),
        ..Default::default()
    };
    p.accept(UpdateState::UpdateAvailable {
        manifest: m.clone(),
    });
    match index {
        2 | 3 => {
            p.begin(Intent::Install);
            if index == 2 {
                p.accept(UpdateState::Downloading {
                    version: m.version,
                    downloaded_bytes: 8_320_000,
                    total_bytes: m.size_bytes,
                });
                p.transfer = Instant::now().checked_sub(std::time::Duration::from_secs(2));
            } else {
                p.accept(UpdateState::Verifying { version: m.version });
            }
        }
        4 => p.accept(UpdateState::ReadOnlyLocation {
            manifest: m,
            reason: "ReadOnlyLocation".into(),
        }),
        5 => p.fail("PawnIO:AbortSharedInUse".into()),
        6 => p.accept(UpdateState::UpToDate {
            checked_at_utc: "2026-12-18T14:45:00Z".parse().unwrap_or_default(),
        }),
        _ => {}
    }
}

#[cfg(test)]
mod tests;
