//! Persistent, thread-local counters for the monitor. No per-process inventory,
//! ETW sessions, driver handles or sampling sleeps are needed on this path.
mod diagnostic;
mod topology;
pub(crate) use diagnostic::DiagnosticCounters;

use windows::{
    Win32::System::{
        Performance::{
            PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT, PDH_FMT_COUNTERVALUE,
            PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PdhAddEnglishCounterW, PdhCollectQueryData,
            PdhGetFormattedCounterValue, PdhOpenQueryW,
        },
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
    },
    core::{HSTRING, Owned, PCWSTR},
};

#[derive(Clone, Debug, Default)]
pub struct CoreSample {
    pub index: u32,
    pub load_pct: Option<f64>,
    pub clock_mhz: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct CpuMemorySample {
    pub name: String,
    pub total_pct: Option<f64>,
    pub performance_pct: Option<f64>,
    pub effective_mhz: Option<f64>,
    pub cores: Vec<CoreSample>,
    pub load_pct: Option<f64>,
    pub used_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
}

pub(super) struct CpuMemorySampler {
    name: String,
    query: Option<Owned<PDH_HQUERY>>,
    total: Counters,
    cores: Vec<Vec<Counters>>,
    reference_mhz: Option<f64>,
}

#[derive(Default)]
struct Counters {
    load: Option<PDH_HCOUNTER>,
    performance: Option<PDH_HCOUNTER>,
    mhz: Option<f64>,
}

fn open() -> Option<Owned<PDH_HQUERY>> {
    let mut handle = PDH_HQUERY::default();
    // SAFETY: null selects local live data, the output is a writable handle.
    if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut handle) } != 0 || handle.is_invalid() {
        return None;
    }
    // SAFETY: this is the query's sole owner. Closing it closes all counters.
    Some(unsafe { Owned::new(handle) })
}

impl Counters {
    fn new(query: Option<&Owned<PDH_HQUERY>>, instance: &str, mhz: Option<f64>) -> Self {
        let add = |suffix: &str| {
            let query = query?;
            let path = HSTRING::from(format!(
                r"\Processor Information({instance})\% Processor {suffix}"
            ));
            let mut handle = PDH_HCOUNTER::default();
            // SAFETY: live query, terminated path, writable counter output.
            let status = unsafe { PdhAddEnglishCounterW(**query, &path, 0, &mut handle) };
            (status == 0 && !handle.is_invalid()).then_some(handle)
        };
        Self {
            // Match the session sampler. Select a fallback only once, so a
            // transient failure never changes the meaning of an active row.
            load: add("Utility").or_else(|| add("Time")),
            performance: add("Performance"),
            mhz,
        }
    }
}

fn value(counter: Option<PDH_HCOUNTER>) -> Option<f64> {
    let handle = counter?;
    // PDH_FMT_NOCAP100 is missing from windows-rs. Turbo routinely exceeds 100%.
    const FORMAT: PDH_FMT = PDH_FMT(PDH_FMT_DOUBLE.0 | 0x8000);
    let mut out = PDH_FMT_COUNTERVALUE::default();
    // SAFETY: private counter from the still-live query, matching value storage.
    if unsafe { PdhGetFormattedCounterValue(handle, FORMAT, None, &mut out) } != 0
        || !matches!(out.CStatus, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA)
    {
        return None;
    }
    // SAFETY: requested a double, successful call and valid PDH sample.
    let reading = unsafe { out.Anonymous.doubleValue };
    (reading.is_finite() && reading >= 0.).then_some(reading)
}

fn collect(query: &Owned<PDH_HQUERY>) -> bool {
    // SAFETY: only the owning sensor thread uses this live query.
    unsafe { PdhCollectQueryData(**query) == 0 }
}

fn clock(mhz: Option<f64>, pct: Option<f64>) -> Option<f64> {
    let base = mhz?;
    let pct = pct?;
    let result = base * pct / 100.;
    (base > 0. && pct >= 0. && result.is_finite()).then_some(result)
}

fn mean(items: impl Iterator<Item = Option<f64>>) -> Option<f64> {
    let mut sum = 0.;
    let mut count = 0;
    for x in items {
        // Missing SMT siblings must not be counted as idle or silently dropped.
        sum += x?;
        count += 1;
    }
    if count == 0 {
        None
    } else {
        Some(sum / f64::from(count))
    }
}

fn memory(sample: &mut CpuMemorySample, total: u64, avail: u64) {
    if total > 0
        && let Some(used) = total.checked_sub(avail)
    {
        sample.load_pct = Some(used as f64 * 100. / total as f64);
        sample.used_bytes = Some(used);
        sample.available_bytes = Some(avail);
    }
}

impl CpuMemorySampler {
    pub(super) fn new() -> Self {
        let name = topology::brand();
        let logical = topology::logical_processors();
        let query = open();
        let total = Counters::new(query.as_ref(), "_Total", None);
        let mut cores = Vec::<Vec<Counters>>::new();
        // Keep core numbers compact in hardware order. SMT siblings share one
        // core, and efficiency cores are not paired with the next core.
        let mut previous = None;
        for lp in &logical {
            if previous != Some(lp.core) {
                previous = Some(lp.core);
                cores.push(Vec::new());
            }
            if let Some(core) = cores.last_mut() {
                let counters = lp
                    .instance
                    .as_ref()
                    .map(|name| Counters::new(query.as_ref(), name, lp.mhz))
                    .unwrap_or_default();
                core.push(counters);
            }
        }
        let reference_mhz = logical
            .first()
            .and_then(|cpu| cpu.mhz)
            .filter(|base| logical.iter().all(|c| c.mhz == Some(*base)));
        // Prime rate counters. Device inventory can run before the first read.
        if let Some(q) = query.as_ref() {
            collect(q);
        }
        Self {
            name,
            query,
            total,
            cores,
            reference_mhz,
        }
    }

    pub(super) fn sample(&mut self) -> CpuMemorySample {
        let mut result = CpuMemorySample {
            name: self.name.clone(),
            cores: Vec::with_capacity(self.cores.len()),
            ..Default::default()
        };
        let mut mem = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: full structure initialized with its documented byte size.
        if unsafe { GlobalMemoryStatusEx(&mut mem) }.is_ok() {
            memory(&mut result, mem.ullTotalPhys, mem.ullAvailPhys);
        }
        let ready = self.query.as_ref().is_some_and(collect);
        if ready {
            result.total_pct = value(self.total.load).map(|v| v.min(100.));
            result.performance_pct = value(self.total.performance);
            result.effective_mhz = clock(self.reference_mhz, result.performance_pct);
        }
        for (index, threads) in self.cores.iter().enumerate() {
            let mut core = CoreSample {
                index: index as u32,
                ..Default::default()
            };
            if ready {
                core.load_pct = mean(threads.iter().map(|t| value(t.load).map(|v| v.min(100.))));
                core.clock_mhz = mean(threads.iter().map(|t| clock(t.mhz, value(t.performance))));
            }
            result.cores.push(core);
        }
        // Heterogeneous nominal frequencies cannot use a single global multiplier.
        if result.effective_mhz.is_none() {
            result.effective_mhz = mean(result.cores.iter().map(|core| core.clock_mhz));
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turbo_and_smt_keep_their_units_and_missing_values() {
        assert_eq!(clock(Some(3600.), Some(125.)), Some(4500.));
        assert_eq!(clock(Some(2400.), Some(90.)), Some(2160.));
        assert_eq!(clock(None, Some(90.)), None);
        assert_eq!(clock(Some(0.), Some(90.)), None);
        assert_eq!(clock(Some(3600.), Some(f64::NAN)), None);
        assert_eq!(mean([Some(40.), Some(80.)].into_iter()), Some(60.));
        assert_eq!(mean([Some(40.), None].into_iter()), None);
        assert_eq!(mean(std::iter::empty()), None);
    }

    #[test]
    fn physical_memory_load_ignores_inconsistent_sources() {
        let mut s = CpuMemorySample::default();
        memory(&mut s, 0, 0);
        memory(&mut s, 100, 101);
        assert!(s.load_pct.is_none() && s.used_bytes.is_none() && s.available_bytes.is_none());
        memory(&mut s, 64 << 30, 16 << 30);
        assert_eq!(s.load_pct, Some(75.));
        assert_eq!(s.used_bytes, Some(48 << 30));
        assert_eq!(s.available_bytes, Some(16 << 30));
    }
}
