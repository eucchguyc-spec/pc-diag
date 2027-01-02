//! Sample-time protection. Each limit has its own uninterrupted hold interval.
//! Never substitute zero when a sensor disappears during cooling.
use diag_model::{AiGpuConfig, AiGpuReading, AiGpuTripAction};
use std::time::Duration;

pub(super) fn total_power(readings: &[AiGpuReading]) -> Option<f64> {
    if readings.is_empty() {
        return None;
    }
    readings
        .iter()
        .map(|r| power(r.telemetry.power_watts))
        .sum()
}
fn power(x: Option<f64>) -> Option<f64> {
    x.filter(|w| w.is_finite() && *w >= 0.)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Action {
    Pause,
    Resume,
    Abort,
}

#[derive(Debug)]
pub(super) struct Trigger {
    pub slot: Option<usize>,
    pub action: Action,
    pub description: String,
    pub evidence: diag_model::AiGpuGuardEvidence,
}
#[derive(Default)]
struct Limit {
    since: Option<Duration>,
    cooling: Option<Duration>,
}
impl Limit {
    fn poll(
        &mut self,
        now: Duration,
        sample: Option<f64>,
        max: f64,
        temp: bool,
        cfg: &AiGpuConfig,
    ) -> Option<(Action, &'static str)> {
        if let Some(start) = self.cooling {
            if sample.is_some_and(|v| v <= max - cfg.hysteresis_c) {
                *self = Self::default();
                return Some((Action::Resume, "回落"));
            }
            if now.saturating_sub(start) >= Duration::from_secs(60) {
                return Some((Action::Abort, "冷卻逾時"));
            }
            return None;
        }
        let Some(v) = sample.filter(|v| *v > max) else {
            self.since = None;
            return None;
        };
        let emergency = if temp { v >= max + 5. } else { v >= max * 1.15 };
        let elapsed = now
            .saturating_sub(*self.since.get_or_insert(now))
            .as_secs_f64();
        if !emergency && elapsed < cfg.trip_hold_secs {
            return None;
        }
        let action = if temp && cfg.on_trip == AiGpuTripAction::CooldownPause {
            self.cooling = Some(now);
            Action::Pause
        } else {
            Action::Abort
        };
        Some((
            action,
            if emergency {
                "極端超限"
            } else {
                "持續超限"
            },
        ))
    }
}

#[derive(Default)]
pub(super) struct Guard {
    cards: Vec<[Limit; 4]>,
    total: Limit,
}
impl Guard {
    pub fn paused(&self, slot: usize) -> bool {
        self.cards
            .get(slot)
            .is_some_and(|limits| limits.iter().any(|v| v.cooling.is_some()))
    }
    // Selection order and identity are fixed for the life of a run.
    pub fn update(
        &mut self,
        now: Duration,
        rows: &[AiGpuReading],
        cfg: &AiGpuConfig,
    ) -> Vec<Trigger> {
        self.cards.resize_with(rows.len(), Default::default);
        let mut triggers = Vec::new();
        let mut check = |limit: &mut Limit,
                         slot: Option<usize>,
                         name: &str,
                         temp: bool,
                         value: Option<f64>,
                         max: f64| {
            if let Some((action, reason)) = limit.poll(now, value, max, temp, cfg) {
                let unit = if temp { "°C" } else { "W" };
                let actual = value.map_or_else(|| "—".into(), |x| format!("{x:.1}"));
                let outcome = match action {
                    Action::Pause => "暫停",
                    Action::Resume => "已冷卻",
                    Action::Abort => "中止",
                };
                triggers.push(Trigger {
                    slot,
                    action,
                    evidence: diag_model::AiGpuGuardEvidence {
                        metric: name.into(),
                        measured: value,
                        limit: max,
                        unit: unit.into(),
                        action: format!("{action:?}"),
                        reason: reason.into(),
                        contributors: if slot.is_none() {
                            rows.to_vec()
                        } else {
                            Vec::new()
                        },
                    },
                    description: format!(
                        "{outcome} · {name} {actual} {unit} / {max:.1} {unit} · {reason}"
                    ),
                });
            }
        };
        for (i, (r, limits)) in rows.iter().zip(&mut self.cards).enumerate() {
            let t = &r.telemetry;
            let slot = Some(i);
            if cfg.core_enabled {
                check(
                    &mut limits[0],
                    slot,
                    "GPU",
                    true,
                    t.core_temp_c.map(f64::from),
                    cfg.max_core_temp_c,
                );
            }
            if cfg.vram_enabled {
                check(
                    &mut limits[1],
                    slot,
                    "VRAM",
                    true,
                    t.memory_junction_temp_c.map(f64::from),
                    cfg.max_vram_or_hotspot_temp_c,
                );
                check(
                    &mut limits[2],
                    slot,
                    "Hotspot",
                    true,
                    t.hotspot_temp_c.map(f64::from),
                    cfg.max_vram_or_hotspot_temp_c,
                );
            }
            if cfg.per_gpu_enabled {
                check(
                    &mut limits[3],
                    slot,
                    "單卡",
                    false,
                    power(t.power_watts),
                    cfg.max_per_gpu_watts,
                );
            }
        }
        if cfg.total_enabled {
            check(
                &mut self.total,
                None,
                "全卡總功耗",
                false,
                total_power(rows),
                cfg.max_total_gpu_watts,
            );
        }
        triggers
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use diag_model::GpuTelemetry;
    fn r(core: i32, watts: f64) -> AiGpuReading {
        AiGpuReading {
            telemetry: GpuTelemetry {
                core_temp_c: Some(core),
                power_watts: Some(watts),
                ..Default::default()
            },
            ..Default::default()
        }
    }
    fn tick(g: &mut Guard, ms: u64, rows: &[AiGpuReading], cfg: &AiGpuConfig) -> Vec<Trigger> {
        g.update(Duration::from_millis(ms), rows, cfg)
    }
    #[test]
    fn hold_is_continuous_and_limit_specific() {
        let mut g = Guard::default();
        let c = AiGpuConfig::default();
        for (ms, core) in [(0, 89), (1999, 91), (2000, 88), (2001, 89), (4000, 90)] {
            assert!(tick(&mut g, ms, &[r(core, 101.)], &c).is_empty());
        }
        assert_eq!(
            tick(&mut g, 4001, &[r(90, 101.)], &c)[0].action,
            Action::Abort
        );
        assert_eq!(
            tick(&mut Guard::default(), 0, &[r(93, 0.)], &c)[0].action,
            Action::Abort
        );
    }
    #[test]
    fn electrical_trip_never_cools_and_incomplete_totals_do_not_trip() {
        let c = AiGpuConfig {
            per_gpu_enabled: true,
            total_enabled: true,
            max_per_gpu_watts: 200.,
            max_total_gpu_watts: 300.,
            on_trip: AiGpuTripAction::CooldownPause,
            ..Default::default()
        };
        let mut g = Guard::default();
        let none = AiGpuReading::default();
        assert!(tick(&mut g, 0, &[r(68, 201.), r(60, 110.)], &c).is_empty());
        assert!(tick(&mut g, 1999, &[none.clone(), none.clone()], &c).is_empty());
        assert_eq!(total_power(&[r(68, 212.), none.clone()]), None);
        let single = tick(&mut g, 2000, &[none, r(67, 230.)], &c);
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].slot, Some(1));
        assert_eq!(single[0].action, Action::Abort);
        let all = tick(&mut g, 2100, &[r(60, 172.), r(60, 173.)], &c);
        assert_eq!(all[0].slot, None);
        assert_eq!(all[0].evidence.measured, Some(345.));
        assert_eq!(all[0].evidence.contributors.len(), 2);
        assert_eq!(all[0].action, Action::Abort);
        let mut g = Guard::default();
        let both = [r(55, 205.), r(55, 101.)];
        assert!(tick(&mut g, 0, &both, &c).is_empty());
        assert_eq!(tick(&mut g, 2000, &both, &c).len(), 2);
    }
    #[test]
    fn paused_until_all_tripped_sensors_recover_or_timeout() {
        let c = AiGpuConfig {
            on_trip: AiGpuTripAction::CooldownPause,
            ..Default::default()
        };
        let mut g = Guard::default();
        let mut hot = r(95, 70.);
        hot.telemetry.hotspot_temp_c = Some(107);
        assert_eq!(tick(&mut g, 0, &[hot.clone()], &c).len(), 2);
        assert!(tick(&mut g, 50, &[r(81, 0.)], &c).is_empty());
        assert_eq!(
            tick(&mut g, 100, &[r(80, 0.)], &c)[0].action,
            Action::Resume
        );
        assert!(g.paused(0));
        let mut cool = r(74, 0.);
        cool.telemetry.hotspot_temp_c = Some(94);
        assert_eq!(tick(&mut g, 200, &[cool], &c)[0].action, Action::Resume);
        assert!(!g.paused(0));
        assert_eq!(tick(&mut g, 1000, &[hot], &c)[0].action, Action::Pause);
        assert_eq!(
            tick(&mut g, 61000, &[AiGpuReading::default()], &c)[0].action,
            Action::Abort
        );
    }
}
