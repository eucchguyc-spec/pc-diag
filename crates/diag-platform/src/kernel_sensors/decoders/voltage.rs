//! Physical bounds are a final check, never a way to identify an input.
use diag_model::{KernelSensorSnapshot, VoltageReading};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Rail {
    Core,
    V3,
    V5,
    V12,
}

impl Rail {
    pub(super) fn valid(self, volts: f32) -> Option<f32> {
        let limits = match self {
            Self::Core => 0.4..=1.7,
            Self::V3 => 2.8..=3.7,
            Self::V5 => 4.3..=5.7,
            Self::V12 => 10.5..=13.5,
        };
        limits.contains(&volts).then_some(volts)
    }

    pub(super) fn record(self, out: &mut KernelSensorSnapshot, volts: f32) {
        let Some(volts) = self.valid(volts) else {
            return;
        };
        let label = match self {
            Self::Core => {
                // CPU SVI is sampled before the board ADC and takes priority.
                out.cpu_vcore_v.get_or_insert(volts);
                "CPU Vcore"
            }
            Self::V3 => "+3.3V",
            Self::V5 => "+5V",
            Self::V12 => "+12V",
        };
        if !out.voltages.iter().any(|v| v.label == label) {
            out.voltages.push(VoltageReading {
                label: label.into(),
                volts,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voltage_windows_include_both_limits_but_exclude_saturation() {
        for (rail, low, high) in [
            (Rail::Core, 0.4, 1.7),
            (Rail::V3, 2.8, 3.7),
            (Rail::V5, 4.3, 5.7),
            (Rail::V12, 10.5, 13.5),
        ] {
            for v in [low, high] {
                assert_eq!(rail.valid(v), Some(v));
            }
            for v in [0., low - 0.001, high + 0.001, f32::NAN, f32::INFINITY, 255.] {
                assert!(rail.valid(v).is_none());
            }
        }
    }

    #[test]
    fn board_adc_does_not_duplicate_or_supplant_svi() {
        let mut out = KernelSensorSnapshot::default();
        Rail::Core.record(&mut out, 0.2);
        assert!(out.voltages.is_empty() && out.cpu_vcore_v.is_none());
        Rail::Core.record(&mut out, 1.125);
        Rail::Core.record(&mut out, 1.320);
        assert_eq!(out.voltages.len(), 1);
        assert_eq!(out.voltages[0].volts, 1.125);
        assert_eq!(out.cpu_vcore_v, Some(1.125));
    }
}
