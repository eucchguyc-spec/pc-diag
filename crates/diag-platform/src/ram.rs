//! Process-local allocations, logical processor identities and pressure telemetry.
//! Only the dedicated RAM-test execution path uses these operations.
mod allocation;
mod topology;

pub use allocation::Chunk;
use std::io;
pub use topology::{Cpu, bind_current, cpus, current_cpu};
use windows::{
    Win32::System::{
        Performance::{
            PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE,
            PDH_HCOUNTER, PDH_HQUERY, PdhAddEnglishCounterW, PdhCollectQueryData,
            PdhGetFormattedCounterValue, PdhOpenQueryW,
        },
        ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION},
    },
    core::{Owned, PCWSTR, w},
};

const MIB: u64 = 1 << 20;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MemoryStatus {
    pub available_mib: u64,
    pub commit_mib: u64,
    pub commit_limit_mib: u64,
}

fn status(info: &PERFORMANCE_INFORMATION) -> io::Result<MemoryStatus> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "RAM:PerformanceInfo");
    if !info.PageSize.is_power_of_two()
        || info.PageSize < 4096
        || info.PageSize > 1024 * 1024
        || info.PhysicalTotal == 0
        || info.PhysicalAvailable > info.PhysicalTotal
        || info.CommitLimit == 0
    {
        return Err(invalid());
    }
    let bytes = |pages: usize| {
        (pages as u64)
            .checked_mul(info.PageSize as u64)
            .ok_or_else(invalid)
    };
    // Round free space down and used commit up to avoid budgeting a partial MiB.
    Ok(MemoryStatus {
        available_mib: bytes(info.PhysicalAvailable)? / MIB,
        commit_mib: bytes(info.CommitTotal)?.div_ceil(MIB),
        commit_limit_mib: bytes(info.CommitLimit)? / MIB,
    })
}

/// Physical availability and system-wide commit in one Windows observation.
pub fn memory_status() -> io::Result<MemoryStatus> {
    let mut info = PERFORMANCE_INFORMATION::default();
    // SAFETY: a live, writable SDK output structure and its exact size.
    unsafe { GetPerformanceInfo(&mut info, size_of::<PERFORMANCE_INFORMATION>() as u32) }?;
    status(&info)
}

/// A system-wide disk-read rate for resolving hard page faults. A single
/// read can bring in several pages, and activity can belong to other processes.
pub struct PagingMonitor {
    source: Option<(Owned<PDH_HQUERY>, PDH_HCOUNTER)>,
}

impl Default for PagingMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl PagingMonitor {
    /// Prime the first interval on the polling thread. Missing counters
    /// return None and do not disable the independent commit/physical checks.
    pub fn new() -> Self {
        Self {
            source: paging_query(),
        }
    }
    pub fn sample(&mut self) -> Option<f64> {
        let (query, counter) = self.source.as_ref()?;
        let mut value = PDH_FMT_COUNTERVALUE::default();
        // SAFETY: query owns the counter, both are live on this thread.
        // A PDH failure short-circuits before reading the output union.
        if unsafe { PdhCollectQueryData(**query) } != 0 {
            return None;
        }
        // SAFETY: PDH_FMT_DOUBLE selects the doubleValue union member.
        if unsafe { PdhGetFormattedCounterValue(*counter, PDH_FMT_DOUBLE, None, &mut value) } != 0
            || !matches!(value.CStatus, PDH_CSTATUS_NEW_DATA | PDH_CSTATUS_VALID_DATA)
        {
            return None;
        }
        // SAFETY: PDH completed the query and confirmed a valid double value.
        let rate = unsafe { value.Anonymous.doubleValue };
        (rate.is_finite() && rate >= 0.).then_some(rate)
    }
}

fn paging_query() -> Option<(Owned<PDH_HQUERY>, PDH_HCOUNTER)> {
    let mut raw = PDH_HQUERY::default();
    // SAFETY: null selects local live counters. The output slot is writable.
    if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut raw) } != 0 || raw.is_invalid() {
        return None;
    }
    // SAFETY: sole owner of the query. Closing it also releases its counter.
    let query = unsafe { Owned::new(raw) };
    let mut counter = PDH_HCOUNTER::default();
    // SAFETY: live query, terminated English path and writable handle slot.
    let result =
        unsafe { PdhAddEnglishCounterW(*query, w!(r"\Memory\Page Reads/sec"), 0, &mut counter) };
    if result != 0 || counter.is_invalid() {
        return None;
    }
    // SAFETY: live query handle, immediately collecting the initial sample.
    (unsafe { PdhCollectQueryData(*query) } == 0).then_some((query, counter))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn measured_free_and_commit_space_round_conservatively() {
        let mut sample = PERFORMANCE_INFORMATION {
            PageSize: 4096,
            PhysicalAvailable: 255,
            PhysicalTotal: 2048,
            CommitTotal: 257,
            CommitLimit: 1536,
            ..Default::default()
        };
        let observed = status(&sample).unwrap();
        assert_eq!(
            observed,
            MemoryStatus {
                available_mib: 0,
                commit_mib: 2,
                commit_limit_mib: 6
            }
        );
        sample.PageSize = 65536;
        assert_eq!(status(&sample).unwrap().available_mib, 15);
        sample.PageSize = 0;
        assert!(status(&sample).is_err());
        sample.PageSize = 4096;
        sample.PhysicalAvailable = usize::MAX;
        assert!(status(&sample).is_err());
        sample.PhysicalTotal = usize::MAX;
        if usize::BITS == 64 {
            assert!(status(&sample).is_err());
        }
    }
}
