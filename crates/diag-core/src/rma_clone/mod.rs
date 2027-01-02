//! All UI and CLI writes pass through one policy and one revalidation path.
pub mod safety;
use diag_model::{RmaCloneOptions, RmaRegistryPatch, RmaTargetMode};

#[cfg(windows)]
mod engine;
#[cfg(windows)]
mod layout;
#[cfg(windows)]
mod picker;
#[cfg(windows)]
mod preflight;

pub fn build_registry_patch_plan(
    mode: RmaTargetMode,
    o: &RmaCloneOptions,
) -> Vec<RmaRegistryPatch> {
    let mut out = Vec::new();
    let mut add = |key: &str, name: &str, value: u32| {
        out.push(RmaRegistryPatch {
            key: key.into(),
            name: name.into(),
            value,
        })
    };
    let usb = mode == RmaTargetMode::ExternalUsb;
    add("Control", "PortableOperatingSystem", u32::from(usb));
    let drivers: &[&str] = if usb {
        &["USBXHCI", "USBHUB3", "USBSTOR", "UASPStor", "stornvme"]
    } else {
        &["stornvme", "storahci"]
    };
    for driver in drivers {
        add(&format!(r"Services\{driver}"), "Start", 0);
    }
    if usb {
        add(r"Control\Session Manager\Power", "HiberbootEnabled", 0);
        add(r"Control\BitLocker", "PreventDeviceEncryption", 1);
        if o.offline_internal_san_policy {
            add(r"Services\partmgr\Parameters", "SanPolicy", 4)
        }
    } else if o.restore_internal_san_policy {
        add(r"Services\partmgr\Parameters", "SanPolicy", 1);
    }
    out
}

#[cfg(windows)]
mod jobs {
    use crate::{DiagController, DiagEvent, TaskHandle};
    use diag_model::{NavTab, RmaCloneRequest, RmaPathKind};
    use std::io;
    impl DiagController {
        pub fn list_rma_disks(&self) -> io::Result<TaskHandle> {
            TaskHandle::start("rma-disks", |_, _| {
                diag_platform::rma_clone::inventory::disks().map(DiagEvent::RmaDisks)
            })
        }
        pub fn pick_rma_path(&self, kind: RmaPathKind) -> io::Result<TaskHandle> {
            TaskHandle::start("rma-pick", move |_, _| {
                Ok(super::picker::pick(kind)?
                    .map_or(DiagEvent::Done, |p| DiagEvent::RmaPicked(kind, p)))
            })
        }
        pub fn start_rma_clone(&self, request: RmaCloneRequest) -> io::Result<TaskHandle> {
            let dry = request.dry_run;
            let work = move |cancel: &std::sync::atomic::AtomicBool,
                             tx: &crossbeam_channel::Sender<DiagEvent>| {
                let report = super::engine::run(request, cancel, |p| {
                    if tx.len() < 128 || p.percent >= 100. {
                        let _ = tx.send(DiagEvent::RmaProgress(Box::new(p)));
                    }
                });
                Ok(DiagEvent::RmaReport(Box::new(report)))
            };
            if dry {
                TaskHandle::start("rma-preflight", work)
            } else {
                self.start_test_job(NavTab::RmaClone, "rma-clone", work)
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn usb_and_internal_have_distinct_offline_patch_sets() {
        let o = RmaCloneOptions::default();
        let usb = build_registry_patch_plan(RmaTargetMode::ExternalUsb, &o);
        let has = |rows: &[RmaRegistryPatch], name: &str, v| {
            rows.iter().any(|p| p.name == name && p.value == v)
        };
        for (k, v) in [
            ("PortableOperatingSystem", 1),
            ("SanPolicy", 4),
            ("HiberbootEnabled", 0),
            ("PreventDeviceEncryption", 1),
        ] {
            assert!(has(&usb, k, v));
        }
        for svc in ["USBXHCI", "USBHUB3", "USBSTOR", "UASPStor", "stornvme"] {
            assert!(
                usb.iter().any(|p| p.key == format!(r"Services\{svc}")
                    && p.name == "Start"
                    && p.value == 0)
            );
        }
        let internal = build_registry_patch_plan(RmaTargetMode::InternalMigration, &o);
        assert!(has(&internal, "PortableOperatingSystem", 0));
        assert_eq!(
            internal
                .iter()
                .filter(|p| p.name == "Start" && p.value == 0)
                .count(),
            2
        );
        assert!(
            !internal
                .iter()
                .any(|p| p.name == "SanPolicy" || p.name == "PreventDeviceEncryption")
        );
        let restore = build_registry_patch_plan(
            RmaTargetMode::InternalMigration,
            &RmaCloneOptions {
                restore_internal_san_policy: true,
                ..o
            },
        );
        assert!(has(&restore, "SanPolicy", 1));
        assert!(!has(&restore, "SanPolicy", 4));
    }
}
