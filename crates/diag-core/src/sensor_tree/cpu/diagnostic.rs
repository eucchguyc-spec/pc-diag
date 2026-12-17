//! A dedicated primed PDH query. Match by processor group and logical address,
//! never the order of the counter instances or an assumed SMT stride.
use super::{
    HSTRING, Owned, PDH_HCOUNTER, PDH_HQUERY, PdhAddEnglishCounterW, clock, collect, open,
    topology, value,
};
use diag_model::{CpuDiagCoreSample, CpuDiagTelemetry, CpuTopologyMap};

struct Entry {
    index: usize,
    performance: Option<PDH_HCOUNTER>,
    frequency: Option<PDH_HCOUNTER>,
    nominal: Option<f64>,
}

pub(crate) struct DiagnosticCounters {
    query: Option<Owned<PDH_HQUERY>>,
    entries: Vec<Entry>,
}

impl DiagnosticCounters {
    pub(crate) fn new(map: &CpuTopologyMap) -> Self {
        let query = open();
        let logical = topology::logical_processors();
        let entries = map
            .cores
            .iter()
            .map(|core| {
                let lp = logical.iter().find(|v| {
                    v.core.0 == core.group
                        && core.logical_processor_ids.first() == Some(&u32::from(v.number))
                });
                let add = |counter: &str| {
                    let instance = lp?.instance.as_ref()?;
                    let path =
                        HSTRING::from(format!(r"\Processor Information({instance})\{counter}"));
                    let q = query.as_ref()?;
                    let mut handle = PDH_HCOUNTER::default();
                    // SAFETY: the query owns its counters, path is NUL-terminated,
                    // and output is a valid writable handle-sized slot.
                    let status = unsafe { PdhAddEnglishCounterW(**q, &path, 0, &mut handle) };
                    (status == 0 && !handle.is_invalid()).then_some(handle)
                };
                Entry {
                    index: core.core_index,
                    performance: add("% Processor Performance"),
                    frequency: add("Processor Frequency"),
                    nominal: lp.and_then(|v| v.mhz),
                }
            })
            .collect();
        if let Some(q) = query.as_ref() {
            collect(q);
        }
        Self { query, entries }
    }

    pub(crate) fn sample(&self, hardware: Option<CpuDiagTelemetry>) -> CpuDiagTelemetry {
        let hardware = hardware.unwrap_or_default();
        let ready = self.query.as_ref().is_some_and(collect);
        let cores = self
            .entries
            .iter()
            .map(|e| {
                let msr = hardware.cores.iter().find(|s| s.core_index == e.index);
                let mut reading = msr.cloned().unwrap_or(CpuDiagCoreSample {
                    core_index: e.index,
                    ..Default::default()
                });
                if ready {
                    let perf = value(e.performance).filter(|v| *v <= 1000.);
                    reading.perf_pct = perf.map(|v| v as f32);
                    reading.freq_mhz = clock(e.nominal, perf)
                        .filter(|v| *v > 0.)
                        .or_else(|| value(e.frequency).filter(|v| *v > 0.));
                }
                reading
            })
            .collect();
        CpuDiagTelemetry {
            cores,
            pkg_temp_c: hardware.pkg_temp_c,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn absent_pdh_and_sparse_msr_never_assign_a_ratio_to_another_core() {
        let q = DiagnosticCounters {
            query: None,
            entries: [2, 14]
                .map(|index| Entry {
                    index,
                    performance: None,
                    frequency: None,
                    nominal: None,
                })
                .into_iter()
                .collect(),
        };
        let sample = q.sample(Some(CpuDiagTelemetry {
            pkg_temp_c: Some(63.),
            cores: vec![CpuDiagCoreSample {
                core_index: 14,
                ratio: Some(47.),
                ..Default::default()
            }],
        }));
        assert_eq!(sample.cores[0].ratio, None);
        assert_eq!(sample.cores[1].ratio, Some(47.));
        assert_eq!(sample.pkg_temp_c, Some(63.));
        assert!(
            q.sample(None)
                .cores
                .iter()
                .all(|s| s.ratio.is_none() && s.freq_mhz.is_none())
        );
    }
}
