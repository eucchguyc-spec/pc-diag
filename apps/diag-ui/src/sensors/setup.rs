//! Render data only. Detection, ZIP imports and consent requests are handled
//! off the UI thread. Service advisories never disable a control.
use super::*;
use crate::state::{Action, State};
use diag_model::PawnioStatus::*;
use eframe::egui::{self, Context, RichText, Ui};

const OFFICIAL: &str = "https://pawnio.eu/";
const MODULES: &str = "https://github.com/namazso/PawnIO.Modules/releases/latest";

impl Panel {
    pub fn needs_setup(status: &PawnioStatus) -> bool {
        matches!(
            status,
            MissingPawnIoDriver
                | BundledInstallerReady
                | DriverFilesMissing
                | SystemDriverReadyMissingModules { .. }
                | MissingPortableModules { .. }
                | UnlistedModules { .. }
                | RequiresElevation
                | SignatureOrTrustError { .. }
                | LoadFailed { .. }
        )
    }

    pub fn can_import(&self) -> bool {
        self.can_toggle()
            && matches!(
                self.display_status(),
                SystemDriverReadyMissingModules { .. }
                    | MissingPortableModules { .. }
                    | ReadySystem { .. }
                    | ReadyPortableLocal { .. }
                    | UnlistedModules { .. }
            )
    }

    pub fn awaiting_modules(&self) -> bool {
        // Only a failed activation is a request to connect after import.
        // A passive directory scan leaves the controller Disabled.
        matches!(
            self.status,
            MissingPawnIoDriver
                | SystemDriverReadyMissingModules { .. }
                | MissingPortableModules { .. }
                | UnlistedModules { .. }
        )
    }

    pub fn unlisted(&self) -> Option<&[PawnioModuleInfo]> {
        match self.display_status() {
            UnlistedModules { modules } if !modules.is_empty() => Some(modules),
            _ if !self.advisory.custom_modules.is_empty() => Some(&self.advisory.custom_modules),
            _ => None,
        }
    }

    fn warning(&self, l: Lang) -> Option<String> {
        let detected = &self.advisory.detected_anti_cheats;
        let mut lines = Vec::new();
        if !detected.is_empty() {
            let names = detected.join(" / ");
            lines.push(match l {
                Lang::Zh => format!("防外掛服務運行中 ({names}) · 核心感測器可能影響遊戲啟動，尚未確認衝突"),
                Lang::En => format!("Anti-cheat services running ({names}) · Kernel sensors may affect game launch. Conflict unconfirmed."),
            });
        }
        if self.advisory.detection_error.is_some() {
            lines.push(
                if detected.is_empty() {
                    l.t("無法完整確認防外掛服務狀態", "Anti-cheat checks incomplete")
                } else {
                    l.t(
                        "部分服務狀態未能確認",
                        "Some services could not be verified",
                    )
                }
                .into(),
            );
        }
        // Do not diagnose a missing file, a certificate rejection, or a
        // loaded module's I/O error as interference from another product.
        let blocked_hint = || {
            let names = detected.join(" / ");
            match l {
                Lang::Zh => format!("開啟驅動失敗，可能遭防外掛（{names}）或系統安全策略攔截"),
                Lang::En => format!(
                    "Driver open failed. Anti-cheat ({names}) or system policy may have blocked access."
                ),
            }
        };
        if matches!(self.status, RequiresElevation) && !detected.is_empty() {
            lines.push(blocked_hint());
        } else if let LoadFailed { reason } = self.display_status()
            && [
                "PawnIO:Open:",
                "PawnIO:StartService:",
                "PawnIO:DriverNotRunning",
                "PawnIO:InvalidHandle",
            ]
            .iter()
            .any(|prefix| reason.starts_with(prefix))
        {
            if reason.ends_with(":0x80070002") || reason.ends_with(":0x80070003") {
                lines.push(
                    l.t(
                        "找不到 PawnIO 裝置或路徑，請核對安裝及驅動狀態",
                        "PawnIO device or path missing. Check installation and driver status.",
                    )
                    .into(),
                );
            } else if detected.is_empty() {
                lines.push(
                    l.t(
                        "開啟驅動失敗，請核對驅動狀態及系統安全策略",
                        "Driver open failed. Check driver status and system security policy.",
                    )
                    .into(),
                );
            } else {
                lines.push(blocked_hint());
            }
        }
        if self.session_only {
            lines.push(
                l.t(
                    "無法儲存開關設定，僅本次生效",
                    "Switch setting could not be saved. This session only.",
                )
                .into(),
            );
        }
        (!lines.is_empty()).then(|| lines.join("  ·  "))
    }
}

fn link(ui: &mut Ui, label: &str, url: &'static str) {
    if ui.button(label).on_hover_text(url).clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
}

pub(crate) fn guidance(ctx: &Context, s: &mut State) {
    let l = s.lang;
    // Never hide an advisory just because activation succeeded. Keep both
    // the switch and normal telemetry available while this line is visible.
    let warning = s.sensors.warning(l);
    let custom = s.sensors.status.is_active() && s.sensors.unlisted().is_some();
    if warning.is_some() || custom {
        egui::TopBottomPanel::top("pawnio.advisory")
            .show_separator_line(false)
            .exact_height(30.)
            .frame(
                egui::Frame::new()
                    .fill(theme::BG_SURFACE)
                    .inner_margin(egui::Margin::symmetric(16, 2)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if custom && ui.small_button("CustomModule · SHA-256").clicked() {
                        s.sensors.review = s.sensors.unlisted().map(<[_]>::to_vec);
                    }
                    if let Some(text) = warning {
                        ui.add(
                            egui::Label::new(RichText::new(&text).size(12.).color(AMBER))
                                .truncate(),
                        )
                        .on_hover_text(
                            match &s.sensors.advisory.detection_error {
                                Some(reason) => format!("{text}\n{reason}"),
                                None => text,
                            },
                        );
                    }
                });
            });
    }
    let p = &s.sensors;
    if let Some(action) = p.consent {
        egui::TopBottomPanel::top("pawnio.consent")
            .show_separator_line(false)
            .exact_height(36.)
            .frame(
                egui::Frame::new()
                    .fill(theme::BG_SURFACE)
                    .inner_margin(egui::Margin::symmetric(16, 4)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(14.));
                    ui.label(action.instruction(l));
                });
            });
        return;
    }
    if !p.show_setup || !p.can_toggle() || p.status.is_active() || s.updates.installing() {
        return;
    }
    let (label, color) = if p.display_status() == &RequiresElevation && s.admin {
        (
            l.t(
                "已有管理員權限，仍無法存取 PawnIO",
                "PawnIO access denied even with administrator rights",
            )
            .into(),
            AMBER,
        )
    } else {
        p.label(l)
    };
    let detail = match p.display_status() {
        SystemDriverReadyMissingModules { missing_modules }
        | MissingPortableModules { missing_modules } => missing_modules.join("\n"),
        _ => label.clone(),
    };
    egui::TopBottomPanel::top("pawnio.setup")
        .show_separator_line(false)
        .exact_height(40.)
        .frame(
            egui::Frame::new()
                .fill(theme::BG_SURFACE)
                .inner_margin(egui::Margin::symmetric(16, 6)),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.;
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button("×")
                        .on_hover_text(l.t("關閉", "Dismiss"))
                        .clicked()
                    {
                        s.sensors.dismiss_setup();
                    }
                    if ui.button(l.t("重新偵測", "Detect again")).clicked() {
                        s.send(Action::InspectPawnio);
                    }
                    if s.sensors.auto_enable
                        && ui
                            .button(l.t("關閉自動啟用", "Disable auto-start"))
                            .clicked()
                    {
                        s.send(Action::Pawnio(false));
                    }
                    if s.sensors.can_import() {
                        let tip = if s.sensors.awaiting_modules() {
                            l.t(
                                "匯入符合目前設定的模組後自動連接",
                                "Reconnect if the imported modules meet your settings",
                            )
                        } else {
                            l.t(
                                "匯入後可開啟感測器",
                                "Import only. Use the switch to connect.",
                            )
                        };
                        if ui
                            .button(l.t("匯入模組 ZIP", "Import module ZIP"))
                            .on_hover_text(tip)
                            .clicked()
                        {
                            s.send(Action::ImportPawnio);
                        }
                        if let Some(modules) = s.sensors.unlisted() {
                            if ui.button(l.t("核對 SHA-256", "Review SHA-256")).clicked() {
                                s.sensors.review = Some(modules.to_vec());
                            }
                        } else {
                            link(
                                ui,
                                l.t("前往 PawnIO.Modules", "Get PawnIO.Modules"),
                                MODULES,
                            );
                        }
                    } else if s.sensors.display_status() == &BundledInstallerReady {
                        if ui
                            .add_enabled(
                                s.sensors.consent_available,
                                egui::Button::new(l.t(
                                    "一鍵安裝並啟用核心感測器",
                                    "Install and enable kernel sensors",
                                )),
                            )
                            .on_hover_text(Consent::Install.instruction(l))
                            .on_disabled_hover_text(
                                l.t("請等候目前工作完成", "Wait for the current task to finish"),
                            )
                            .clicked()
                        {
                            s.send(Action::InstallPawnio);
                        }
                    } else if s.sensors.display_status() == &RequiresElevation {
                        if !s.admin
                            && ui
                                .add_enabled(
                                    s.sensors.consent_available,
                                    egui::Button::new(
                                        l.t("以系統管理員身分重開", "Restart as administrator"),
                                    ),
                                )
                                .on_disabled_hover_text(
                                    l.t(
                                        "請等候目前工作完成",
                                        "Wait for the current task to finish",
                                    ),
                                )
                                .clicked()
                        {
                            s.send(Action::ElevatePawnio);
                        }
                    } else {
                        link(
                            ui,
                            l.t("前往 PawnIO 官網安裝", "Get official PawnIO"),
                            OFFICIAL,
                        );
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(label).color(color)).truncate())
                            .on_hover_text(detail);
                    });
                });
            });
        });
}

pub(crate) fn review(ctx: &Context, s: &mut State) {
    let Some(modules) = s.sensors.review.as_ref() else {
        return;
    };
    let l = s.lang;
    let id = egui::Id::new("pawnio.hash-review");
    let mut cancel = false;
    let dialog = egui::Modal::new(id)
        .area(egui::Modal::default_area(id).fade_in(false))
        .frame(theme::modal_frame())
        .backdrop_color(theme::MODAL_SCRIM)
        .show(ctx, |ui| {
            let size = ctx.content_rect().size();
            ui.set_width((size.x - 84.).clamp(360., 630.));
            theme::title(ui, l.t("核對 PawnIO 微模組", "Review PawnIO modules"));
            if let Some(summary) = &s.sensors.review_summary {
                theme::label(ui, summary);
            }
            theme::notice(ui, AMBER, if s.sensors.strict {
                l.t("嚴格模式只載入符合官方 0.2.12 雜湊的模組。",
                    "Strict mode only loads modules matching the official 0.2.12 hashes.")
            } else {
                l.t("以下 SHA-256 不在 0.2.12 清單內。請向發佈者核對來源。官方驅動仍會驗證模組簽章。",
                    "These hashes are not listed for 0.2.12. Verify their source. The official driver still checks module signatures.")
            });
            theme::divider(ui);
            egui::ScrollArea::vertical().max_height((size.y - 260.).max(96.)).show(ui, |ui| {
                for file in modules {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&file.name).strong());
                        ui.label(RichText::new("CustomModule").size(12.).color(AMBER));
                        if ui.small_button(l.t("複製 SHA-256", "Copy SHA-256")).clicked() {
                            ui.ctx().copy_text(file.sha256.clone());
                        }
                    });
                    ui.add(egui::Label::new(RichText::new(&file.sha256).monospace()).wrap().selectable(true));
                }
            });
            theme::divider(ui);
            cancel = ui.button(l.t("關閉  Esc", "Close  Esc")).clicked();
        });
    if cancel || dialog.should_close() {
        s.sensors.review = None;
    }
    if s.sensors.review.is_none() {
        s.sensors.review_summary = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2};

    fn click(ctx: &Context, s: &mut State, label: &str) {
        let mut frame = |events| {
            ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(960., 560.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    crate::shell::show(ctx, s);
                    review(ctx, s);
                },
            )
        };
        for _ in 0..3 {
            frame(vec![]);
        }
        let pos = frame(vec![])
            .shapes
            .iter()
            .find_map(|item| {
                if let Shape::Text(t) = &item.shape
                    && t.galley.text() == label
                {
                    let pos = t.pos + t.galley.size() * 0.5;
                    assert!(
                        !t.galley.elided && item.clip_rect.contains(pos),
                        "clipped {label}"
                    );
                    Some(pos)
                } else {
                    None
                }
            })
            .unwrap_or_else(|| panic!("Missing {label}"));
        frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(vec![Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            }]);
        }
    }

    #[test]
    fn setup_wait_explains_closing_the_window_and_keeps_the_switch_locked() {
        for lang in [Lang::Zh, Lang::En] {
            let ctx = Context::default();
            theme::install(&ctx);
            let mut s = State {
                lang,
                ..Default::default()
            };
            s.sensors.consent = Some(Consent::Install);
            let out = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(960., 560.))),
                    ..Default::default()
                },
                |ctx| crate::shell::show(ctx, &mut s),
            );
            let instruction = Consent::Install.instruction(lang);
            assert!(instruction.contains(lang.t("成功後關閉安裝視窗", "then close its window")));
            assert!(out.shapes.iter().any(|item| {
                matches!(&item.shape,Shape::Text(t) if t.galley.text()==instruction &&
                    !t.galley.elided && item.clip_rect.contains(t.pos + t.galley.size()*0.5))
            }));
            assert!(!s.sensors.can_toggle() && s.actions.is_empty());
        }
    }

    #[test]
    fn compact_label_retains_version_and_tooltip_keeps_full_trust_status() {
        for l in [Lang::Zh, Lang::En] {
            let mut panel = Panel::default();
            panel.transition(
                ActiveAttachedSystem {
                    dll_path: r"C:\Program Files\PawnIO\PawnIOLib.dll".into(),
                    detected_version: "2.2.0".into(),
                },
                &mut None,
            );
            assert!(panel.compact_label(l).0.contains("2.2.0"));
            assert!(panel.compact_label(l).0.contains(l.t("已驗證", "Verified")));
            assert!(panel.label(l).0.contains("OfficialVerified"));
            panel.advisory.custom_modules.push(PawnioModuleInfo {
                name: "IntelMSR.bin".into(),
                sha256: "b".repeat(64),
                trust: diag_model::ModuleTrust::CustomModule,
            });
            assert!(panel.compact_label(l).0.contains(l.t("自訂模組", "Custom")));
            assert!(panel.label(l).0.contains("CustomModule"));
        }
    }

    #[test]
    fn narrow_screens_offer_import_install_restart_and_read_only_hashes() {
        for lang in [Lang::Zh, Lang::En] {
            let ctx = Context::default();
            theme::install(&ctx);
            let mut s = State {
                lang,
                ..Default::default()
            };
            s.sensors.transition(MissingPawnIoDriver, &mut s.snapshot);
            assert!(!s.sensors.can_import());
            click(&ctx, &mut s, lang.t("重新偵測", "Detect again"));
            assert!(matches!(s.actions.pop(), Some(Action::InspectPawnio)));
            s.sensors.transition(BundledInstallerReady, &mut s.snapshot);
            click(
                &ctx,
                &mut s,
                lang.t(
                    "一鍵安裝並啟用核心感測器",
                    "Install and enable kernel sensors",
                ),
            );
            assert!(matches!(s.actions.pop(), Some(Action::InstallPawnio)));
            s.sensors.transition(RequiresElevation, &mut s.snapshot);
            click(
                &ctx,
                &mut s,
                lang.t("以系統管理員身分重開", "Restart as administrator"),
            );
            assert!(matches!(s.actions.pop(), Some(Action::ElevatePawnio)));
            s.sensors.transition(
                SystemDriverReadyMissingModules {
                    missing_modules: vec!["IntelMSR.bin".into()],
                },
                &mut s.snapshot,
            );
            click(&ctx, &mut s, lang.t("匯入模組 ZIP", "Import module ZIP"));
            assert!(matches!(s.actions.pop(), Some(Action::ImportPawnio)));
            let modules = vec![PawnioModuleInfo {
                name: "IntelMSR.bin".into(),
                sha256: "b".repeat(64),
                trust: diag_model::ModuleTrust::UnlistedVersion,
            }];
            s.sensors.transition(
                UnlistedModules {
                    modules: modules.clone(),
                },
                &mut s.snapshot,
            );
            click(&ctx, &mut s, lang.t("核對 SHA-256", "Review SHA-256"));
            assert_eq!(s.sensors.review.as_ref(), Some(&modules));
            assert!(s.actions.is_empty());
            click(&ctx, &mut s, lang.t("關閉  Esc", "Close  Esc"));
            assert!(s.actions.is_empty());
            assert!(s.sensors.review.is_none());
        }
    }

    #[test]
    fn policy_hint_only_follows_driver_open_failure() {
        let mut p = Panel::default();
        p.advisory.detected_anti_cheats = vec!["vgk".into(), "BEService".into()];
        p.transition(ActiveManaged, &mut None);
        let warning = p.warning(Lang::Zh).unwrap();
        assert!(
            p.can_toggle()
                && warning.contains("vgk / BEService")
                && warning.contains("尚未確認衝突")
                && !warning.contains("系統安全策略")
        );
        assert!(p.label(Lang::Zh).0.contains("OfficialVerified"));
        p.advisory.detection_error = Some("vgc: denied".into());
        assert!(p.warning(Lang::Zh).unwrap().contains("部分服務"));
        p.advisory.detection_error = None;
        p.advisory.custom_modules = vec![PawnioModuleInfo {
            name: "IntelMSR.bin".into(),
            sha256: "a".repeat(64),
            trust: diag_model::ModuleTrust::UnlistedVersion,
        }];
        assert!(p.label(Lang::Zh).0.contains("CustomModule"));
        p.transition(
            SignatureOrTrustError {
                reason: "bad".into(),
            },
            &mut None,
        );
        assert!(!p.warning(Lang::Zh).unwrap().contains("系統安全策略"));
        p.transition(
            LoadFailed {
                reason: "PawnIO:Open:0x80070002".into(),
            },
            &mut None,
        );
        let warning = p.warning(Lang::Zh).unwrap();
        assert!(warning.contains("找不到") && !warning.contains("系統安全策略") && p.can_toggle());
        p.advisory.detected_anti_cheats.clear();
        p.transition(
            LoadFailed {
                reason: "PawnIO:DriverNotRunning".into(),
            },
            &mut None,
        );
        let no_services = p.warning(Lang::En).unwrap();
        assert!(!no_services.contains("Anti-cheat"));
        assert!(p.can_toggle());
        p.advisory.detected_anti_cheats.push("vgk".into());
        let before = p.warning(Lang::Zh).unwrap();
        p.transition(RequiresElevation, &mut None);
        assert_eq!(p.warning(Lang::Zh).as_deref(), Some(before.as_str()));
        assert!(
            p.warning(Lang::Zh)
                .unwrap()
                .contains("可能遭防外掛（vgk）或系統安全策略攔截")
                && p.can_toggle()
        );
    }
}
