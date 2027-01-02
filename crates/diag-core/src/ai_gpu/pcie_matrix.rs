//! Decimal GB/s, one direction. PCIe 3–5 use 128b/130b encoding.
//! Reserve 10% for protocol overhead. This is a screening model, not a link guarantee.
use diag_model::{AiGpuDevice, AiPcieMatrix, AiPcieRow, PcieLinkInfo, Severity};

pub fn expected_pcie_bandwidth_gbps(generation: u8, lanes: u8) -> Option<f64> {
    if !matches!(lanes, 1 | 2 | 4 | 8 | 12 | 16 | 32) {
        return None;
    }
    let rate = match generation {
        1 => 2.5 * 0.8,
        2 => 5. * 0.8,
        3..=5 => (1u32 << generation) as f64 * 128. / 130.,
        _ => return None,
    };
    Some(rate * f64::from(lanes) / 8. * 0.90)
}

pub(super) fn layout(devices: &[AiGpuDevice], size: u32) -> AiPcieMatrix {
    AiPcieMatrix {
        rows: devices
            .iter()
            .map(|d| AiPcieRow {
                gpu_index: d.gpu_index,
                peers: vec![None; devices.len()],
                // Start the baseline only after a transfer. Desktop clocks can be stale.
                link: PcieLinkInfo {
                    max_gen: d.initial.link.max_gen,
                    max_width: d.initial.link.max_width,
                    ..Default::default()
                },
                size_mib: if d.vram_mib < 4096 {
                    size.min(128)
                } else {
                    size
                },
                ..Default::default()
            })
            .collect(),
    }
}

pub(super) fn dropped(baseline: &PcieLinkInfo, current: &PcieLinkInfo) -> bool {
    let narrower = current
        .current_width
        .zip(current.max_width.or(baseline.max_width))
        .is_some_and(|(now, max)| now > 0 && now < max);
    narrower
        || matches!(
            (baseline.current_gen, current.current_gen),
            (Some(4..), Some(1 | 2))
        )
        || matches!(
            (baseline.current_width, current.current_width),
            (Some(16..), Some(1..=4))
        )
}

/// Keep the high-water reference separate from the matrix measurement.
/// Comparing before updating catches a same-generation width drop even
/// when the vendor API never returned a maximum link width.
#[derive(Default, Clone)]
pub(super) struct LinkHistory {
    best: PcieLinkInfo,
    consecutive: u8,
}

impl LinkHistory {
    pub fn observe(&mut self, current: &PcieLinkInfo, busy: bool) -> bool {
        if !busy {
            self.consecutive = 0;
            return false;
        }
        let down = dropped(&self.best, current);
        self.consecutive = if down {
            self.consecutive.saturating_add(1)
        } else {
            0
        };
        self.best.current_width = self.best.current_width.max(current.current_width);
        self.best.current_gen = self.best.current_gen.max(current.current_gen);
        self.best.max_gen = self.best.max_gen.max(current.max_gen);
        self.best.max_width = self.best.max_width.max(current.max_width);
        self.consecutive == 2
    }
}

pub(super) fn assess(row: &AiPcieRow) -> Option<(Severity, String)> {
    let l = &row.link;
    if dropped(l, l) {
        return Some((
            Severity::Fail,
            format!("PCIe x{} < x{}", l.current_width?, l.max_width?),
        ));
    }
    let expected = expected_pcie_bandwidth_gbps(l.current_gen?, l.current_width?)?;
    let slowest = row.h2d?.min(row.d2h?);
    (slowest < 0.55 * expected).then(|| {
        (
            Severity::Warn,
            format!("PCIe {slowest:.2} < 55% × {expected:.2} GB/s"),
        )
    })
}

#[cfg(windows)]
pub(super) fn measure(
    mib: u32,
    mut copy: impl FnMut() -> Result<(), String>,
    mut checkpoint: impl FnMut(bool) -> bool,
) -> Result<f64, String> {
    if !checkpoint(false) {
        return Err("cancelled".into());
    }
    copy()?;
    let mut seconds = [0.; 3];
    for s in &mut seconds {
        if !checkpoint(true) {
            return Err("cancelled".into());
        }
        let now = std::time::Instant::now();
        copy()?;
        *s = now.elapsed().as_secs_f64();
    }
    seconds.sort_by(f64::total_cmp);
    if seconds[1] <= 0. {
        return Err("PCIe clock resolution".into());
    }
    Ok(f64::from(mib) * 1048576. / seconds[1] / 1e9)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn negotiated_rates_and_strict_warning_boundary() {
        for (generation, x16) in [(3, 14.17846), (4, 28.35692), (5, 56.71385)] {
            for lanes in [4, 8, 16] {
                let expected = expected_pcie_bandwidth_gbps(generation, lanes).unwrap();
                assert!((expected - x16 * f64::from(lanes) / 16.).abs() < 0.00001);
                let mut row = AiPcieRow {
                    link: PcieLinkInfo {
                        current_gen: Some(generation),
                        current_width: Some(lanes),
                        ..Default::default()
                    },
                    h2d: Some(expected),
                    d2h: Some(expected * 0.55),
                    ..Default::default()
                };
                assert!(assess(&row).is_none());
                row.d2h = Some(expected * 0.549);
                assert_eq!(assess(&row).unwrap().0, Severity::Warn);
                row.link.max_width = Some(32);
                assert_eq!(assess(&row).unwrap().0, Severity::Fail);
            }
        }
        assert!(expected_pcie_bandwidth_gbps(0, 0).is_none());
        let a = PcieLinkInfo {
            current_gen: Some(4),
            current_width: Some(16),
            ..Default::default()
        };
        assert!(dropped(
            &a,
            &PcieLinkInfo {
                current_gen: Some(2),
                ..Default::default()
            }
        ));
        assert!(dropped(
            &a,
            &PcieLinkInfo {
                current_width: Some(4),
                ..Default::default()
            }
        ));
        assert!(!dropped(&a, &PcieLinkInfo::default()));
    }
    #[test]
    fn same_gen_lane_loss_without_reported_max_is_retained() {
        let mut history = LinkHistory::default();
        let link = |width| PcieLinkInfo {
            current_width: Some(width),
            current_gen: Some(4),
            ..Default::default()
        };
        assert!(!history.observe(&link(16), true));
        assert!(!history.observe(&link(4), false));
        assert!(!history.observe(&link(4), true));
        assert!(history.observe(&link(4), true));
        assert!(!history.observe(&link(4), true));
        assert!(!history.observe(&link(16), true));
    }

    #[test]
    fn sparse_ids_do_not_index_the_matrix() {
        for n in [1, 2, 4] {
            let mut m = layout(
                &(0..n)
                    .map(|i| AiGpuDevice {
                        gpu_index: (i * 3 + 1) as u32,
                        ..Default::default()
                    })
                    .collect::<Vec<_>>(),
                256,
            );
            assert_eq!(m.rows.len(), n);
            for row in 0..n {
                m.rows[row].h2d = Some(3.);
                m.rows[row].d2h = Some(4.);
                for col in 0..n {
                    let rate = (10 * row + col) as f64;
                    m.rows[row].peers[col] = Some(rate);
                    assert_eq!(
                        m.cell(row, col),
                        if row == col {
                            "3.00 / 4.00".into()
                        } else {
                            format!("{rate:.2}")
                        }
                    );
                }
            }
            assert_eq!(m.cell(n, n), "—");
            assert_eq!(m.cell(0, n), "—");
        }
    }
}
