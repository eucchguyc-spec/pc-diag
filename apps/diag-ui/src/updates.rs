//! The modal only renders status from the controller. It never reads the
//! network, writes settings or decides whether downloaded bytes are trusted.
use crate::{
    sensors::CYAN,
    state::{Action, Lang, State},
    theme::{self, AMBER, BLUE, GREEN, HOVER, MUTED, RED, TEXT},
};
use diag_model::{UpdateCheckTrigger, UpdateManifest, UpdatePromptDecision, UpdateState};
use eframe::egui::{self, Align, Context, FontId, Layout, Rect, RichText, Sense, Ui, pos2, vec2};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Intent {
    Check,
    Install,
    Skip,
    Later,
    ResetSkip,
    SetStartup(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingNotice {
    SessionOnly,
    Failed,
}

pub(crate) struct Panel {
    pub visible: bool,
    pub releases: Option<String>,
    pub enabled: bool,
    pub check_on_startup: bool,
    pub skipped_version: String,
    pub saving: bool,
    pub notice: Option<SettingNotice>,
    status: UpdateState,
    running: Option<Intent>,
    transfer: Option<Instant>,
    // Retain the verified offer for release notes while streaming an asset.
    details: Option<UpdateManifest>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            visible: false,
            releases: None,
            enabled: true,
            check_on_startup: true,
            skipped_version: String::new(),
            saving: false,
            notice: None,
            status: UpdateState::Idle,
            running: None,
            transfer: None,
            details: None,
        }
    }
}

impl Panel {
    pub fn installing(&self) -> bool {
        self.running == Some(Intent::Install)
    }

    pub fn writing(&self) -> bool {
        self.installing() || self.saving
    }

    // Both classes have been authenticated. Only offered() permits installation.
    pub fn candidate(&self) -> Option<&UpdateManifest> {
        match &self.status {
            UpdateState::UpdateAvailable { manifest }
            | UpdateState::ReadOnlyLocation { manifest, .. } => Some(manifest),
            _ => None,
        }
    }

    pub fn accept_startup(&mut self, status: UpdateState, busy: bool, dismissed: bool) {
        if !self.enabled
            || !self.check_on_startup
            || self.visible
            || self.running.is_some()
            || self.saving
        {
            return;
        }
        let manifest = match &status {
            UpdateState::UpdateAvailable { manifest }
            | UpdateState::ReadOnlyLocation { manifest, .. } => manifest,
            _ => return,
        };
        let decision = diag_updater::manifest::evaluate_update_prompt(
            diag_updater::VERSION,
            &manifest.version,
            &self.skipped_version,
            UpdateCheckTrigger::StartupAuto,
            busy,
            dismissed,
        );
        match decision {
            Ok(UpdatePromptDecision::ShowModal) => self.visible = true,
            Ok(UpdatePromptDecision::BadgeOnly) => {}
            _ => return,
        }
        self.accept(status);
    }

    pub fn preference_saved(&mut self) -> bool {
        self.notice = None;
        self.visible
            && self.skipped_version.is_empty()
            && matches!(self.status, UpdateState::Skipped { .. })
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
        if intent == Intent::Check {
            self.notice = None;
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
    let tint = if badge || active { TEXT } else { MUTED };
    if active {
        p.rect_filled(rect, theme::RADIUS_CONTROL, HOVER);
    }
    if badge {
        p.circle_filled(rect.left_center() + vec2(5., 0.), 3., theme::DATA_SERIES);
    }
    crate::shell::focus(ui, &response);
    let mut layout =
        egui::text::LayoutJob::simple_singleline(label.to_owned(), FontId::monospace(12.5), tint);
    layout.wrap =
        egui::text::TextWrapping::truncate_at_width(rect.width() - if badge { 16. } else { 10. });
    let galley = p.layout_job(layout);
    p.galley(
        rect.center() + vec2(if badge { 4. } else { 0. }, 0.) - galley.size() * 0.5,
        galley,
        tint,
    );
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
        if manual && s.updates.running.is_none() && !s.updates.saving {
            s.send(Action::Update(Intent::Check));
        }
    }
}

fn release_notes(ui: &mut Ui, l: Lang, m: &UpdateManifest, screen_height: f32, link: Option<&str>) {
    ui.horizontal(|ui| {
        theme::label(ui, l.t("目前版本", "Current"));
        theme::mono(ui, concat!("v", env!("CARGO_PKG_VERSION")));
        ui.label(RichText::new("→").color(MUTED));
        theme::label(ui, l.t("最新版本", "Latest"));
        ui.label(
            RichText::new(format!("v{}", m.version))
                .monospace()
                .strong()
                .color(TEXT)
                .size(18.),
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
        if let Some(url) = link {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                release_button(ui, l, url, false);
            });
        }
    });
    theme::label(ui, l.t("版本說明", "Release notes"));
    egui::Frame::new()
        .fill(theme::BG)
        .inner_margin(11)
        .corner_radius(0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Release notes are text only. They cannot cause remote image loads,
            // register executable links or override the validated Releases URL.
            egui::ScrollArea::vertical()
                .id_salt(("update-notes", &m.version))
                .max_height((screen_height - 455.).clamp(60., 170.))
                .show(ui, |ui| {
                    let notes = m.notes_markdown.trim();
                    ui.add(
                        egui::Label::new(if notes.is_empty() { "—" } else { notes })
                            .wrap()
                            .selectable(true),
                    );
                });
        });
    let files = if m.asset_name.ends_with("-windows-x64-full.zip") {
        l.t(
            "完整版保留設定、報告、本機 SYS、DLL 和自訂模組。更新官方微模組及安裝檔，安裝程式只會在你按下安裝按鈕後啟動。",
            "Full package keeps settings, reports, local SYS/DLL files and custom modules. It updates official modules and saves PawnIO Setup. Only you can start the installer."
        )
    } else {
        l.t(
            "保留 config.toml、reports/、snapshots/、logs/ 和本機 PawnIO 檔案。此更新包只更新主程式及文件。",
            "Keeps config.toml, reports/, snapshots/, logs/ and local PawnIO files. This package updates the apps and documentation only."
        )
    };
    ui.label(RichText::new(files).color(MUTED).size(13.));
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

/// The application reports a code plus technical details. Rules status
/// carries just the code. Only return fixed local text for either channel.
pub(crate) fn failure_reason(l: Lang, message: &str) -> Option<&'static str> {
    let code = message
        .strip_prefix("UpdateNetworkUnavailable [")
        .and_then(|details| details.split([' ', ']']).next())
        .unwrap_or(message);
    Some(match code {
        "DnsTimeout" => l.t("DNS 查詢逾時", "DNS lookup timed out"),
        "DnsFailure" => l.t("DNS 無法解析主機名稱", "DNS lookup failed"),
        "ConnectTimeout" => l.t("建立連線逾時", "Connection timed out"),
        "ResponseTimeout" => l.t("等候伺服器回應逾時", "Response timed out"),
        "BodyTimeout" => l.t("讀取回應內容逾時", "Response body timed out"),
        "TotalTimeout" => l.t("已超過整體時限", "Overall time limit reached"),
        "ConnectionLost" => l.t("網絡連線中斷", "Connection interrupted"),
        "TlsFailure" => l.t("TLS 安全連線失敗", "TLS handshake failed"),
        "TransportError" | "UpdateNetworkUnavailable" => {
            l.t("網絡請求失敗", "Network request failed")
        }
        "UpdateHTTP 403" => l.t("HTTP 403 拒絕存取", "HTTP 403 forbidden"),
        "UpdateHTTP 404" => l.t("HTTP 404 找不到檔案", "HTTP 404 file not found"),
        "UpdateHTTP 429" => l.t("HTTP 429 請求過多", "HTTP 429 too many requests"),
        "UpdateHTTP 502" => l.t("HTTP 502 閘道錯誤", "HTTP 502 bad gateway"),
        "UpdateHTTP 503" => l.t("HTTP 503 服務暫停", "HTTP 503 service unavailable"),
        "UpdateHTTP 504" => l.t("HTTP 504 閘道逾時", "HTTP 504 gateway timeout"),
        s if s.starts_with("UpdateHTTP ") => l.t("HTTP 回應異常", "Unexpected HTTP response"),
        "UpdateSignatureInvalid" => l.t("Ed25519 簽章不符", "Invalid Ed25519 signature"),
        "UpdateAssetHashMismatch" => l.t("SHA-256 不符", "SHA-256 mismatch"),
        "UpdateAssetSizeMismatch" => l.t("檔案大小不符", "File size mismatch"),
        "UpdateManifestInvalid" => l.t("更新資料格式無效", "Invalid update data"),
        "UpdateVersionInvalid" => l.t("版本驗證失敗", "Version check failed"),
        "UpdateUrlNotAllowed" => l.t("不允許此更新來源", "Update source not allowed"),
        "UpdatePublicKeyNotBound" => l.t("未綁定發佈公鑰", "Missing verification key"),
        _ => return None,
    })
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
    .or_else(|| failure_reason(l, message))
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
            theme::notice(ui, GREEN, l.t("目前已是最新版本", "Up to date"));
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
            theme::notice(
                ui,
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
            theme::notice(
                ui,
                GREEN,
                format!("v{version}  ·  {}", l.t("準備重新啟動", "Restarting")),
            );
        }
        ReadOnlyLocation { reason, manifest } => {
            if reason == "UpdateRequiresManualInstall" {
                let min = manifest.min_supported_from.as_deref().unwrap_or("—");
                theme::notice(
                    ui,
                    AMBER,
                    match l {
                        Lang::Zh => format!("原地更新需要 v{min} 或以上，請手動下載。"),
                        Lang::En => {
                            format!("In-place update requires v{min} or later. Download manually.")
                        }
                    },
                );
            } else {
                theme::notice(
                    ui,
                    AMBER,
                    l.t(
                        "安裝位置唯讀，請到 GitHub Releases 下載。",
                        "Read-only location. Download from GitHub Releases.",
                    ),
                );
            }
        }
        Skipped { .. } => {}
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

fn preferences(ui: &mut Ui, l: Lang, panel: &Panel, can_save: bool) -> Option<Intent> {
    let mut action = None;
    ui.horizontal(|ui| {
        let mut check = panel.check_on_startup;
        let toggle = egui::Checkbox::new(
            &mut check,
            l.t("啟動時自動檢查更新", "Check for updates at startup"),
        );
        if ui.add_enabled(panel.enabled && can_save, toggle).changed() {
            action = Some(Intent::SetStartup(check));
        }
        if !panel.skipped_version.is_empty() {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(can_save, egui::Button::new(l.t("重設", "Reset")).small())
                    .clicked()
                {
                    action = Some(Intent::ResetSkip);
                }
                let label = format!("{} v{}", l.t("已跳過", "Skipped"), panel.skipped_version);
                ui.add(
                    egui::Label::new(RichText::new(&label).monospace().size(12.5).color(AMBER))
                        .truncate(),
                )
                .on_hover_text(label);
            });
        }
    });
    if let Some(notice) = panel.notice {
        let msg = match notice {
            SettingNotice::SessionOnly => l.t(
                "目前目錄唯讀，僅本次啟動略過",
                "Read-only location. Skipped for this session only.",
            ),
            SettingNotice::Failed => l.t(
                "設定未能儲存，原有設定已保留",
                "Could not save. Previous settings retained.",
            ),
        };
        theme::notice(ui, AMBER, msg);
    }
    action
}

fn release_button(ui: &mut Ui, l: Lang, url: &str, primary: bool) {
    let label = l.t("前往 GitHub Releases", "Open GitHub Releases");
    let button = if primary {
        theme::primary(ui, label)
    } else {
        ui.small_button(label)
    };
    // The URL comes only from the validated repository setting.
    if button.on_hover_text(url).clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
}

fn choices(ui: &mut Ui, l: Lang, panel: &Panel, install_allowed: bool) -> Option<Intent> {
    let mut selected = None;
    ui.horizontal(|ui| {
        if panel.candidate().is_some() {
            if ui.button(l.t("跳過此版本", "Skip version")).clicked() {
                selected = Some(Intent::Skip);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if panel.offered().is_some() {
                    if ui
                        .add_enabled_ui(install_allowed, |ui| {
                            theme::primary(ui, l.t("立即更新並重開", "Download and restart"))
                        })
                        .inner
                        .clicked()
                    {
                        selected = Some(Intent::Install);
                    }
                } else if let Some(url) = &panel.releases {
                    release_button(ui, l, url, true);
                }
                if ui.button(l.t("稍後提醒", "Remind later")).clicked() {
                    selected = Some(Intent::Later);
                }
            });
        } else {
            if let Some(url) = &panel.releases {
                release_button(ui, l, url, false);
            }
            if panel.running.is_none() && panel.enabled {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(l.t("重新檢查", "Check again")).clicked() {
                        selected = Some(Intent::Check);
                    }
                });
            }
        }
    });
    selected
}

pub(crate) fn modal(ctx: &Context, s: &mut State, install_allowed: bool, can_save: bool) {
    let p = &s.updates;
    if !p.visible {
        return;
    }
    let l = s.lang;
    let locked = p.installing() || matches!(p.status, UpdateState::ReadyToRestart { .. });
    let mut close = false;
    let mut selected = None;
    let mut rules_action = None;
    let id = egui::Id::new("update-details");
    let dialog = egui::Modal::new(id)
        .area(egui::Modal::default_area(id).fade_in(false))
        .frame(theme::modal_frame().inner_margin(20.))
        .backdrop_color(theme::MODAL_SCRIM)
        .show(ctx, |ui| {
            let size = ctx.content_rect().size();
            ui.set_width((size.x - 90.).clamp(400., 608.));
            ui.spacing_mut().item_spacing.y = if size.y < 650. { 7. } else { 10. };
            ui.horizontal(|ui| {
                let title = if let Some(m) = p.candidate().filter(|_| !locked) {
                    format!("{} v{}", l.t("發現新版本", "Update available"), m.version)
                } else {
                    l.t("軟件更新", "Software update").to_owned()
                };
                ui.allocate_ui(vec2(ui.available_width() - 104., 30.), |ui| {
                    ui.add(egui::Label::new(RichText::new(&title).size(20.).strong()).truncate())
                        .on_hover_text(title);
                });
                if !locked {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        close = ui.button(l.t("關閉  Esc", "Close  Esc")).clicked();
                    });
                }
            });
            if let Some(m) = p.manifest() {
                let link = if !locked && p.offered().is_some() {
                    p.releases.as_deref()
                } else {
                    None
                };
                release_notes(ui, l, m, size.y, link);
            }
            status(ui, l, p, install_allowed);
            if !locked {
                ui.separator();
                selected = preferences(ui, l, p, can_save && !p.saving);
                rules_action = crate::rules::controls(ui, l, &s.rules, can_save && !p.saving);
                ui.separator();
                if p.saving {
                    theme::label(ui, l.t("儲存設定中…", "Saving settings…"));
                } else if let Some(intent) = choices(ui, l, p, install_allowed) {
                    selected = Some(intent);
                }
            }
        });
    if !locked && (close || dialog.should_close() || selected == Some(Intent::Later)) {
        let has_offer = p.candidate().is_some();
        s.updates.visible = false;
        if has_offer {
            s.send(Action::Update(Intent::Later));
        }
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
        // A synthetic future release keeps the startup prompt test independent of package bumps.
        version:"999.0.1".into(),
        channel:"stable".into(),
        published_at_utc:"2026-12-18T02:30:00Z".parse().unwrap_or_default(),
        size_bytes:12_800_000,
        notes_markdown:lang.t(
            "• 啟動時在背景檢查更新，測試期間只顯示徽章。\n• 可選擇稍後提醒、跳過此版本或立即更新。\n• 區分 DNS、連線及伺服器回應逾時。",
            "• Check for updates on startup without interrupting tests.\n• Install now, defer the reminder or skip this version.\n• Distinguish DNS, connection and response timeouts."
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
        7 => p.accept(UpdateState::ReadOnlyLocation {
            manifest: UpdateManifest {
                min_supported_from: Some("999.0.0".into()),
                ..m
            },
            reason: "UpdateRequiresManualInstall".into(),
        }),
        8 => {
            p.skipped_version.clone_from(&m.version);
            p.notice = Some(SettingNotice::SessionOnly);
            p.accept(UpdateState::Skipped { version: m.version });
        }
        9 => {
            p.check_on_startup = false;
            p.skipped_version = m.version;
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
