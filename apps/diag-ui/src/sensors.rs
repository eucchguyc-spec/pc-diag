//! Live sensor state stays separate from immutable snapshots and background jobs.
use crate::{
    state::{Lang, Page},
    theme::{self, AMBER, MUTED, RED},
};
use diag_model::{
    KernelSensorSnapshot, PawnioAdvisory, PawnioModuleInfo, PawnioStatus, SystemSnapshot,
};
use eframe::egui::Color32;
use std::sync::Arc;

mod setup;
pub(crate) use setup::{guidance, review};

pub const CYAN: Color32 = theme::TEXT_SECONDARY;

fn access_denied(l: Lang) -> &'static str {
    diag_core::pawnio_service_hint("5", l == Lang::Zh).unwrap_or("RequiresElevation")
}

fn failure_text(l: Lang, reason: &str) -> String {
    let hint = diag_core::pawnio_service_hint(reason, l == Lang::Zh)
        .unwrap_or(l.t("載入失敗", "Load failed"));
    format!("{hint} · {reason}")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Consent {
    Install,
    Elevate,
}

impl Consent {
    pub fn instruction(self, l: Lang) -> &'static str {
        match self {
            Self::Install => l.t(
                "請在 PawnIO Setup 完成安裝。成功後關閉安裝視窗，pc-diag 會自動連接。",
                "Finish installing in PawnIO Setup, then close its window. pc-diag will connect automatically.",
            ),
            Self::Elevate => l.t("等待系統管理員授權", "Waiting for administrator consent"),
        }
    }
}

pub struct Panel {
    pub status: PawnioStatus,
    pub pending: Option<bool>,
    pub checking: bool,
    pub importing: bool,
    pub consent: Option<Consent>,
    pub consent_feedback: Option<String>,
    pub consent_available: bool,
    pub advisory: PawnioAdvisory,
    pub auto_enable: bool,
    pub auto_prompt: bool,
    pub strict: bool,
    pub starting: bool,
    pub session_only: bool,
    // File inventory must never become a live controller status or a snapshot.
    pub discovered: Option<PawnioStatus>,
    pub show_setup: bool,
    pub installer_dismissed: bool,
    pub review: Option<Vec<PawnioModuleInfo>>,
    pub review_summary: Option<String>,
    pub live: bool,
    pub interval_ms: u64,
    sample: Option<Box<KernelSensorSnapshot>>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            status: PawnioStatus::Disabled,
            pending: None,
            checking: false,
            importing: false,
            consent: None,
            consent_feedback: None,
            consent_available: true,
            advisory: PawnioAdvisory::default(),
            auto_enable: true,
            auto_prompt: true,
            strict: false,
            starting: false,
            session_only: false,
            discovered: None,
            show_setup: false,
            installer_dismissed: false,
            review: None,
            review_summary: None,
            live: true,
            interval_ms: 1000,
            sample: None,
        }
    }
}

impl Panel {
    pub fn display_status(&self) -> &PawnioStatus {
        if self.status.is_active() {
            &self.status
        } else {
            self.discovered.as_ref().unwrap_or(&self.status)
        }
    }

    pub fn can_toggle(&self) -> bool {
        self.pending.is_none() && !self.checking && !self.importing && self.consent.is_none()
    }
    pub fn dismiss_setup(&mut self) {
        self.show_setup = false;
        if self.display_status() == &PawnioStatus::BundledInstallerReady {
            self.installer_dismissed = true;
        }
    }
    pub fn safe_status(&self) -> PawnioStatus {
        if self.pending.is_some() {
            PawnioStatus::Disabled
        } else {
            self.status.clone()
        }
    }
    pub fn poll_on(&self, page: Page) -> bool {
        self.status.is_active()
            && self.live
            && self.pending.is_none()
            && matches!(page, Page::Overview | Page::Platform)
    }
    pub fn clear(&mut self, snapshot: &mut Option<Arc<SystemSnapshot>>) {
        self.sample = None;
        if let Some(s) = snapshot
            && (s.kernel_sensors.is_some() || s.sensor_tree.is_some())
        {
            let snap = Arc::make_mut(s);
            snap.kernel_sensors = None;
            if let Some(tree) = snap.sensor_tree.as_mut() {
                tree.invalidate_kernel(self.safe_status());
            }
        }
    }
    pub fn transition(&mut self, status: PawnioStatus, snapshot: &mut Option<Arc<SystemSnapshot>>) {
        // Close may already be queued during startup. Never revive the UI
        // with a late "active" acknowledgement from that earlier request.
        if self.pending == Some(false) && status.is_active() {
            return;
        }
        let changed = !status.is_active() || status != self.status;
        self.discovered = None;
        self.review = None;
        self.review_summary = None;
        self.show_setup = Self::needs_setup(&status)
            && (!self.starting
                || status != PawnioStatus::BundledInstallerReady
                || (self.auto_enable && self.auto_prompt && !self.installer_dismissed));
        self.starting = false;
        if status == PawnioStatus::Disabled {
            self.advisory = PawnioAdvisory::default();
        }
        self.status = status;
        self.pending = None;
        if changed {
            self.clear(snapshot);
        }
    }
    pub fn accept(&mut self, reading: Box<KernelSensorSnapshot>) {
        if self.pending.is_none() && self.status.is_active() && reading.status == self.status {
            self.sample = Some(reading);
        }
    }
    pub fn reading(&self) -> Option<&KernelSensorSnapshot> {
        self.sample.as_deref().filter(|s| {
            self.status.is_active() && self.pending.is_none() && s.status == self.status
        })
    }
    /// Short second line of the toolbar switch. The full technical status
    /// remains available in its tooltip and on the diagnostics page.
    pub fn compact_label(&self, l: Lang) -> (String, Color32) {
        use PawnioStatus::*;
        if let Some(action) = self.consent {
            return (
                match action {
                    Consent::Install => l.t("等待安裝視窗關閉", "Waiting for Setup to close"),
                    Consent::Elevate => l.t("等待授權", "Awaiting consent"),
                }
                .into(),
                MUTED,
            );
        }
        if !self.can_toggle() {
            return self.label(l);
        }
        let source = match self.display_status() {
            ActiveAttachedSystem {
                detected_version, ..
            } => format!("{} v{detected_version}", l.t("系統版", "System")),
            ActiveManaged => l.t("免安裝", "Portable").into(),
            ActiveAttached => l.t("共用服務", "Attached").into(),
            BundledInstallerReady => return (l.t("可安裝", "Setup available").into(), CYAN),
            _ => return self.label(l),
        };
        if self.advisory.custom_modules.is_empty() {
            (format!("{source} · {}", l.t("已驗證", "Verified")), CYAN)
        } else {
            (format!("{source} · {}", l.t("自訂模組", "Custom")), AMBER)
        }
    }

    pub fn label(&self, l: Lang) -> (String, Color32) {
        use PawnioStatus::*;
        if let Some(action) = self.consent {
            return (action.instruction(l).into(), MUTED);
        }
        if self.importing {
            return (l.t("匯入微模組中", "Importing modules").into(), MUTED);
        }
        if self.checking {
            return (l.t("檢查 PawnIO 中", "Checking PawnIO").into(), theme::BLUE);
        }
        if let Some(enable) = self.pending {
            return (
                if enable {
                    l.t("檢查及連接中", "Connecting")
                } else {
                    l.t("正在關閉", "Disconnecting")
                }
                .into(),
                theme::BLUE,
            );
        }
        let (mut text, color): (String, Color32) = match self.display_status() {
            Disabled => (
                l.t("未連接 (純 User-Mode)", "Off · User mode").into(),
                MUTED,
            ),
            ActiveManaged => (
                l.t("本機免安裝套件 · 已啟用", "Portable kit · Active")
                    .into(),
                CYAN,
            ),
            ActiveAttached => (
                l.t("已連接現有服務", "Attached to existing service").into(),
                CYAN,
            ),
            ActiveAttachedSystem {
                detected_version, ..
            } => (
                format!(
                    "{} (v{detected_version})",
                    l.t("系統版 PawnIO", "System PawnIO")
                ),
                CYAN,
            ),
            ReadySystem {
                version,
                modules_loaded,
                modules_total,
            }
            | ReadyPortableLocal {
                version,
                modules_loaded,
                modules_total,
            } => {
                let source = if matches!(self.display_status(), ReadySystem { .. }) {
                    l.t("系統版 PawnIO", "System PawnIO")
                } else {
                    l.t("本機免安裝套件", "Portable kit")
                };
                (
                    format!(
                        "{source} (v{version}) · {} {modules_loaded}/{modules_total}",
                        l.t("檔案就緒", "Files ready")
                    ),
                    MUTED,
                )
            }
            MissingPawnIoDriver => (
                l.t("未偵測到官方 PawnIO", "Official PawnIO not detected")
                    .into(),
                AMBER,
            ),
            BundledInstallerReady => (
                l.t(
                    "隨附官方 PawnIO 安裝程式",
                    "Official PawnIO installer available",
                )
                .into(),
                CYAN,
            ),
            SystemDriverReadyMissingModules { .. } => (
                l.t(
                    "已偵測系統版 PawnIO，尚缺微模組",
                    "System PawnIO · Missing modules",
                )
                .into(),
                AMBER,
            ),
            MissingPortableModules { .. } => (
                l.t("本機免安裝套件尚缺微模組", "Portable kit · Missing modules")
                    .into(),
                AMBER,
            ),
            SignatureOrTrustError { reason } => (
                format!(
                    "{} · {reason}",
                    l.t("簽章或信任驗證失敗", "Signature or trust check failed")
                ),
                RED,
            ),
            RequiresElevation => (access_denied(l).into(), AMBER),
            UnlistedModules { modules } => (
                format!(
                    "{} · {}",
                    if self.strict {
                        l.t(
                            "嚴格模式 · 僅接受已核實模組",
                            "Strict mode · verified modules only",
                        )
                    } else {
                        "CustomModule"
                    },
                    modules.len()
                ),
                AMBER,
            ),
            BlockedByAntiCheat { detected } => (
                format!(
                    "{} ({})",
                    l.t("偵測到防外掛", "Anti-cheat detected"),
                    detected.join(" / ")
                ),
                AMBER,
            ),
            DriverFilesMissing => (
                l.t("本機 PawnIO 套件不完整", "Incomplete portable kit")
                    .into(),
                AMBER,
            ),
            LoadFailed { reason } => (failure_text(l, reason), RED),
        };
        if self.status.is_active() {
            text.push_str(if self.advisory.custom_modules.is_empty() {
                " · OfficialVerified"
            } else {
                " · CustomModule"
            });
        }
        (text, color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn service_failures_show_localized_recovery_and_keep_diagnostic_codes() {
        for (code, message) in [
            (
                "0x80070431",
                "偵測到同名 PawnIO 服務已存在，請確認系統是否已安裝官方 PawnIO 或重啟程式",
            ),
            (
                "0x80070430",
                "PawnIO 服務正等待系統釋放，請關閉其他硬體監控程式或重新開機後再試",
            ),
            (
                "0x80070005",
                "權限不足，請以系統管理員身分執行以啟用核心感測器",
            ),
        ] {
            let reason = format!("PawnIO:CreateService:{code}");
            let panel = Panel {
                status: PawnioStatus::LoadFailed {
                    reason: reason.clone(),
                },
                ..Default::default()
            };
            assert_eq!(panel.label(Lang::Zh).0, format!("{message} · {reason}"));
            assert!(panel.label(Lang::En).0.contains(code));
        }
        let panel = Panel {
            status: PawnioStatus::RequiresElevation,
            ..Default::default()
        };
        assert_eq!(panel.label(Lang::Zh).0, access_denied(Lang::Zh));
    }

    #[test]
    fn late_samples_cannot_reappear_after_failure_or_shutdown() {
        let mut panel = Panel::default();
        let mut snapshot = Some(Arc::new(SystemSnapshot::new(
            std::time::SystemTime::now().into(),
            14,
            None,
        )));
        let sample = KernelSensorSnapshot {
            status: PawnioStatus::ActiveAttached,
            cpu_package_temp_c: Some(55.),
            ..Default::default()
        };
        panel.accept(Box::new(sample.clone()));
        assert!(panel.reading().is_none());
        panel.transition(sample.status.clone(), &mut snapshot);
        panel.accept(Box::new(sample.clone()));
        assert_eq!(panel.reading(), Some(&sample));
        for page in [Page::Overview, Page::Platform] {
            assert!(panel.poll_on(page));
        }
        assert!(!panel.poll_on(Page::Session));
        panel.live = false;
        assert!(!panel.poll_on(Page::Platform));
        Arc::make_mut(snapshot.as_mut().unwrap()).kernel_sensors = Some(sample.clone());
        panel.transition(
            PawnioStatus::LoadFailed {
                reason: "PawnIO:Open:0x80070002".into(),
            },
            &mut snapshot,
        );
        panel.accept(Box::new(sample.clone()));
        assert!(panel.reading().is_none() && panel.can_toggle());
        assert!(snapshot.unwrap().kernel_sensors.is_none());
        panel.pending = Some(false);
        panel.transition(sample.status, &mut None);
        assert_eq!(panel.pending, Some(false));
        panel.transition(PawnioStatus::Disabled, &mut None);
        assert!(panel.can_toggle());
    }
}
