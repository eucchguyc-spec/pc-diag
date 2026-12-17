//! Live sensor state stays separate from immutable snapshots and background jobs.
use crate::{
    state::{Lang, Page},
    theme::{self, AMBER, MUTED, RED},
};
use diag_model::{KernelSensorSnapshot, PawnioStatus, SystemSnapshot};
use eframe::egui::Color32;
use std::sync::Arc;

pub const CYAN: Color32 = Color32::from_rgb(96, 210, 235);

pub struct Panel {
    pub status: PawnioStatus,
    pub pending: Option<bool>,
    pub checking: bool,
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
            live: true,
            interval_ms: 1000,
            sample: None,
        }
    }
}

impl Panel {
    pub fn blocked(&self) -> bool {
        matches!(self.status, PawnioStatus::BlockedByAntiCheat { .. })
    }
    pub fn can_toggle(&self) -> bool {
        self.pending.is_none() && !self.checking && !self.blocked()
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
    pub fn label(&self, l: Lang) -> (String, Color32) {
        use PawnioStatus::*;
        if self.checking {
            return (l.t("檢查服務中", "Checking services").into(), theme::BLUE);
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
        match &self.status {
            Disabled => (
                l.t("未載入 (純 User-Mode)", "Off · User mode").into(),
                MUTED,
            ),
            ActiveManaged => (
                l.t(
                    "已載入 · 臨時模式 (退出自動卸載)",
                    "Temporary · Unloads on exit",
                )
                .into(),
                CYAN,
            ),
            ActiveAttached => (
                l.t("已連接現有服務", "Attached to existing service").into(),
                CYAN,
            ),
            BlockedByAntiCheat { detected } => (
                format!(
                    "{} ({})",
                    l.t("反作弊避讓", "Anti-cheat block"),
                    detected.join(" / ")
                ),
                AMBER,
            ),
            DriverFilesMissing => (
                l.t("缺少 drivers/pawnio 檔案", "Missing drivers/pawnio files")
                    .into(),
                AMBER,
            ),
            LoadFailed { reason } => (
                format!("{} · {reason}", l.t("載入失敗", "Load failed")),
                RED,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_samples_cannot_reappear_after_block_or_shutdown() {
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
            PawnioStatus::BlockedByAntiCheat {
                detected: vec!["vgk".into()],
            },
            &mut snapshot,
        );
        panel.accept(Box::new(sample.clone()));
        assert!(panel.reading().is_none() && !panel.can_toggle());
        assert!(snapshot.unwrap().kernel_sensors.is_none());
        panel.pending = Some(false);
        panel.transition(sample.status, &mut None);
        assert_eq!(panel.pending, Some(false));
        panel.transition(PawnioStatus::Disabled, &mut None);
        assert!(panel.can_toggle());
    }
}
