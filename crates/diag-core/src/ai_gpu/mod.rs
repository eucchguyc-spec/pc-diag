//! Local synthetic AI workloads. No model files, driver service or downloads.
#[cfg(any(windows, test))]
mod guard;
pub mod pcie_matrix;
#[cfg(windows)]
mod telemetry;
#[cfg(windows)]
pub use telemetry::list;
#[cfg(windows)]
mod compute;
mod export;
#[cfg(windows)]
mod run;
pub use export::markdown;

use diag_model::{AiGpuConfig, AiGpuDevice, AiGpuMode};
use std::io;

/// Allocate whole Prefill + Decode pairs using a bounded error accumulator.
/// Every 100 pairs contain exactly the selected number of FP16 pairs.
pub fn fp16_round(pair: u64, pct: u32) -> bool {
    let p = pct.min(100);
    ((pair % 100) as u32 * p + 50) % 100 + p >= 100
}

fn validate(config: &AiGpuConfig, devices: &[AiGpuDevice]) -> io::Result<()> {
    config.validate()?;
    let invalid = |s| io::Error::new(io::ErrorKind::InvalidInput, s);
    if devices.is_empty() {
        return Err(invalid("AiGpu:NoDevice"));
    }
    if matches!(
        config.mode,
        AiGpuMode::MultiGpuPipeline | AiGpuMode::MultiGpuSyncBurst
    ) && devices.len() < 2
    {
        return Err(invalid("AiGpu:TwoDevicesRequired"));
    }
    for (i, d) in devices.iter().enumerate() {
        if d.luid.is_empty()
            || devices[..i].iter().any(|p| {
                p.gpu_index == d.gpu_index
                    || p.luid.eq_ignore_ascii_case(&d.luid)
                    || p.bdf
                        .as_ref()
                        .zip(d.bdf.as_ref())
                        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
            })
        {
            return Err(invalid("AiGpu:InvalidDeviceIdentity"));
        }
    }
    Ok(())
}

#[cfg(windows)]
impl crate::DiagController {
    pub fn start_ai_gpu(
        &self,
        mut cfg: AiGpuConfig,
        devices: Vec<AiGpuDevice>,
    ) -> io::Result<crate::TaskHandle> {
        cfg.fp16_ratio_pct = cfg.fp16_ratio_pct.min(100);
        validate(&cfg, &devices)?;
        let lease = crate::heavy::HeavyLease::cpu().map_err(|e| {
            if e.kind() == io::ErrorKind::WouldBlock {
                io::Error::new(e.kind(), "AiGpu:HeavyTaskBusy")
            } else {
                e
            }
        })?;
        self.start_test_job(
            diag_model::NavTab::AiGpu,
            "diag-ai-gpu",
            move |cancel, tx| {
                let _reservation = lease;
                let report = run::execute(&cfg, &devices, cancel, tx)?;
                Ok(crate::DiagEvent::AiGpuReport(Box::new(report)))
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mix_and_sparse_slot_selection() {
        for pct in [0, 20, 50, 100, 120, u32::MAX] {
            assert_eq!(
                (0..100).filter(|&round| fp16_round(round, pct)).count(),
                pct.min(100) as usize
            );
        }
        let c = AiGpuConfig {
            mode: AiGpuMode::MultiGpuPipeline,
            ..Default::default()
        };
        let a = AiGpuDevice {
            gpu_index: 7,
            luid: "0x0AB".into(),
            ..Default::default()
        };
        let mut b = AiGpuDevice {
            gpu_index: 2,
            luid: "0x0ab".into(),
            ..Default::default()
        };
        assert!(validate(&c, std::slice::from_ref(&a)).is_err());
        assert!(validate(&c, &[a.clone(), b.clone()]).is_err());
        b.luid = "0x099".into();
        assert!(validate(&c, &[a, b]).is_ok());
    }
    #[cfg(windows)]
    #[test]
    fn portable_round_trip_preserves_settings() {
        use crate::{AppConfig, DiagController, PortablePaths};
        use std::fs;
        let dir = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        let paths = PortablePaths::new(dir.path());
        let legacy = "[ui]\nlocal_time=false # retained\n[update]\nenabled=false\n[kernel_sensors]\nauto_enable=false\n";
        fs::write(paths.config(), legacy).unwrap();
        let app = AppConfig::load(&paths, false).unwrap();
        assert_eq!(app.ai_gpu_test, AiGpuConfig::default());
        let controller = DiagController::new(app, paths.clone());
        let cfg = AiGpuConfig {
            total_enabled: true,
            max_total_gpu_watts: 545.,
            max_core_temp_c: 78.,
            fp16_ratio_pct: 0,
            ..Default::default()
        };
        controller.save_ai_gpu(&cfg).unwrap().join().unwrap();
        let app = AppConfig::load(&paths, false).unwrap();
        assert_eq!(app.ai_gpu_test, cfg);
        assert!(!app.update.enabled && !app.kernel_sensors.auto_enable);
        assert!(
            fs::read_to_string(paths.config())
                .unwrap()
                .contains("# retained")
        );
        let bad = AiGpuConfig {
            max_core_temp_c: f64::NAN,
            ..cfg
        };
        assert!(controller.save_ai_gpu(&bad).is_err());
    }
}
