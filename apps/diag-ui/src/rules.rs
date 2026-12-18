//! Rules share the update dialog but have no install/restart or link actions.
use crate::{
    state::{Action, Lang},
    theme::{AMBER, BLUE, GREEN, MUTED},
};
use diag_core::{DiagController, KnownErrorsIndex};
use diag_model::KnownErrorsStatus;
use eframe::egui::{self, Context, RichText, Ui};
use std::time::{Duration, Instant};

pub(crate) struct Panel {
    pub status: KnownErrorsStatus,
    pub enabled: bool,
    pub checking: bool,
    pub saving: bool,
    pub error: bool,
    pub highlight: Option<Instant>,
}
impl Default for Panel {
    fn default() -> Self {
        let index = diag_model::builtin_known_errors_index();
        Self {
            status: KnownErrorsStatus {
                db_version: index.db_version(),
                entry_count: index.len(),
                source: "builtin".into(),
                auto_update_enabled: true,
                ..Default::default()
            },
            enabled: true,
            checking: false,
            saving: false,
            error: false,
            highlight: None,
        }
    }
}

fn key() -> egui::Id {
    egui::Id::new("pc-diag.rules.index")
}

// One immutable Arc snapshot per frame. No egui code runs under a data lock.
pub fn bind(ctx: &Context, controller: &DiagController, version: u64) {
    if ctx
        .data(|d| d.get_temp::<KnownErrorsIndex>(key()))
        .is_some_and(|db| db.db_version() == version)
    {
        return;
    }
    let view = controller.known_errors_snapshot();
    ctx.data_mut(|d| d.insert_temp(key(), view));
}
pub fn index(ui: &Ui) -> KnownErrorsIndex {
    ui.data(|d| d.get_temp::<KnownErrorsIndex>(key()))
        .unwrap_or_else(|| diag_model::builtin_known_errors_index().clone())
}

pub fn controls(ui: &mut Ui, l: Lang, p: &Panel, can_save: bool) -> Option<Action> {
    let mut action = None;
    let s = &p.status;
    let flash = s.last_outcome != "failed"
        && p.highlight
            .is_some_and(|t| t.elapsed() < Duration::from_secs(10));
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 5.;
        let last = s
            .last_checked_at_utc
            .map(|t| t.format("%H:%M UTC").to_string())
            .unwrap_or_else(|| "—".into());
        let auto = if !p.enabled {
            l.t("停用", "Off")
        } else if s.auto_update_enabled {
            l.t("自動更新已啟用", "Auto on")
        } else {
            l.t("手動更新", "Manual")
        };
        let text = match l {
            Lang::Zh => format!(
                "規則庫 v{} ({} 條規則) · {auto} · 上次檢查 {last}",
                s.db_version, s.entry_count
            ),
            Lang::En => format!(
                "Rules v{} ({} entries) · {auto} · Checked {last}",
                s.db_version, s.entry_count
            ),
        };
        ui.label(RichText::new(text).monospace().size(12.5).color(if flash {
            GREEN
        } else {
            MUTED
        }));
        ui.horizontal(|ui| {
            let mut auto = s.auto_update_enabled && p.enabled;
            if ui
                .add_enabled(
                    p.enabled && can_save && !p.saving && !p.checking,
                    egui::Checkbox::new(&mut auto, l.t("自動更新規則庫", "Auto-update rules")),
                )
                .changed()
            {
                action = Some(Action::ToggleRules(auto))
            }
            if ui
                .add_enabled(
                    p.enabled && !p.saving && !p.checking,
                    egui::Button::new(l.t("立即檢查", "Check rules")),
                )
                .clicked()
            {
                action = Some(Action::CheckRules)
            }
            let (msg, color) = if p.error {
                (
                    l.t("操作失敗，設定未變", "Settings unchanged").to_string(),
                    AMBER,
                )
            } else if p.saving {
                (l.t("儲存中…", "Saving…").into(), MUTED)
            } else if p.checking {
                (l.t("驗證中…", "Verifying…").into(), BLUE)
            } else if s.last_outcome == "failed" {
                let why = s
                    .last_error
                    .as_deref()
                    .and_then(|code| crate::updates::failure_reason(l, code))
                    .unwrap_or_else(|| l.t("檢查失敗", "Check failed"));
                (
                    format!("{why} · {}", l.t("保留現有規則", "Rules retained")),
                    AMBER,
                )
            } else if s.last_outcome == "incompatible" {
                (l.t("需要新版程式", "Newer app required").into(), AMBER)
            } else if s.source == "memory" {
                (
                    l.t("記憶體熱套用（目錄唯讀）", "In memory · cache unavailable")
                        .into(),
                    if flash { GREEN } else { AMBER },
                )
            } else if flash {
                let verb = if s.last_outcome == "auto_updated" {
                    l.t("已自動更新至", "Auto-updated to ")
                } else {
                    l.t("已更新至", "Updated to ")
                };
                (format!("{verb}v{}", s.db_version), GREEN)
            } else if matches!(s.last_outcome.as_str(), "up_to_date" | "not_modified") {
                (l.t("已是最新", "Up to date").into(), MUTED)
            } else if s.source == "cache" {
                (l.t("已驗簽快取", "Verified cache").into(), MUTED)
            } else if s.source == "builtin" {
                (l.t("內建", "Built in").into(), MUTED)
            } else {
                (l.t("已驗簽", "Verified").into(), MUTED)
            };
            ui.add(egui::Label::new(RichText::new(&msg).size(12.).color(color)).truncate())
                .on_hover_text(msg);
        });
    });
    action
}

#[test]
fn open_code_details_receive_the_new_index_without_restart_or_commands() {
    let ctx = Context::default();
    crate::theme::install(&ctx);
    let ctrl = DiagController::new(
        diag_core::AppConfig::default(),
        diag_core::PortablePaths::new("unused"),
    );
    let mut next = diag_model::builtin_known_errors();
    next.db_version += 1;
    let version = next.db_version;
    let marker = "Updated WHEA <plain text>";
    next.entries
        .iter_mut()
        .find(|r| r.id == "whea-19-corrected")
        .unwrap()
        .title = marker.into();
    let visible = || {
        let out = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                crate::codes::inline(ui, Lang::Zh, "WHEA 19", &Default::default(), Some("System"));
            });
        });
        assert!(out.platform_output.commands.is_empty());
        out.shapes
            .iter()
            .any(|s| matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()==marker))
    };
    assert!(!visible());
    *ctrl.known_errors().write().unwrap() = KnownErrorsIndex::new(next);
    bind(&ctx, &ctrl, version);
    assert!(visible());
}
