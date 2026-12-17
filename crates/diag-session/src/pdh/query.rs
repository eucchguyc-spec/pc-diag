//! Keep all PDH handles private to the owning thread and query.
use std::collections::HashMap;

use windows::Win32::System::Performance::{
    PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT, PDH_FMT_COUNTERVALUE,
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_INVALID_DATA,
    PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhGetFormattedCounterValue, PdhOpenQueryW,
};
use windows::core::{HSTRING, Owned, PCWSTR};

#[derive(Copy, Clone, Debug, Hash, PartialEq, Eq)]
pub(super) enum Counter {
    Total,
    Cores,
    Performance,
    PageReads,
    Dpc,
    Interrupt,
    Disk,
    ProcessId,
    ProcessCpu,
    Engines,
    Dedicated,
}

use Counter::*;

const PATHS: &[(Counter, &str)] = &[
    (Total, r"\Processor Information(_Total)\% Processor Utility"),
    (Cores, r"\Processor Information(*)\% Processor Utility"),
    (
        Performance,
        r"\Processor Information(_Total)\% Processor Performance",
    ),
    (PageReads, r"\Memory\Page Reads/sec"),
    (Dpc, r"\Processor(_Total)\% DPC Time"),
    (Interrupt, r"\Processor(_Total)\% Interrupt Time"),
    (Disk, r"\PhysicalDisk(*)\Avg. Disk sec/Read"),
    (ProcessId, r"\Process(*)\ID Process"),
    (ProcessCpu, r"\Process(*)\% Processor Time"),
    // Filter *engtype_3D and *engtype_Copy after reading a single wildcard array.
    (Engines, r"\GPU Engine(*)\Utilization Percentage"),
    (Dedicated, r"\GPU Adapter Memory(*)\Dedicated Usage"),
];

// PDH_FMT_NOCAP100 from pdh.h is absent from the generated bindings. Keep turbo
// performance >100% and multi-core process percentages intact until normalization.
const FORMAT: PDH_FMT = PDH_FMT(PDH_FMT_DOUBLE.0 | 0x8000);

pub(super) struct Query {
    // windows-rs Owned<PDH_HQUERY> calls PdhCloseQuery, freeing every counter.
    handle: Owned<PDH_HQUERY>,
    counters: HashMap<Counter, PDH_HCOUNTER>,
    scratch: Buffer,
}

fn report(reasons: &mut Vec<String>, operation: &str, status: u32) {
    let reason = format!("PDH {operation} (0x{status:08X})");
    if !reasons.contains(&reason) {
        reasons.push(reason);
    }
}

impl Query {
    pub(super) fn open(reasons: &mut Vec<String>) -> Option<Self> {
        let mut handle = PDH_HQUERY::default();
        // SAFETY: null selects real-time data. The output points to a live handle slot.
        let status = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut handle) };
        if status != 0 || handle.is_invalid() {
            report(reasons, "OpenQuery", status);
            return None;
        }
        // SAFETY: a successful open transferred unique ownership of this query.
        let handle = unsafe { Owned::new(handle) };
        let mut counters = HashMap::new();
        for &(key, path) in PATHS {
            let mut counter = PDH_HCOUNTER::default();
            // SAFETY: live query, NUL-terminated English path, writable counter output.
            let status =
                unsafe { PdhAddEnglishCounterW(*handle, &HSTRING::from(path), 0, &mut counter) };
            if status == 0 && !counter.is_invalid() {
                counters.insert(key, counter);
            } else {
                report(reasons, path, status);
            }
        }
        Some(Self {
            handle,
            counters,
            scratch: Buffer::default(),
        })
    }

    pub(super) fn collect(&self, reasons: &mut Vec<String>) -> bool {
        // SAFETY: used synchronously on the thread owning the live query.
        let status = unsafe { PdhCollectQueryData(*self.handle) };
        if status != 0 {
            report(reasons, "CollectQueryData", status);
        }
        status == 0
    }

    pub(super) fn single(&self, key: Counter, reasons: &mut Vec<String>) -> Option<f64> {
        let &counter = self.counters.get(&key)?;
        let mut value = PDH_FMT_COUNTERVALUE::default();
        // SAFETY: live counter belonging to this query, valid output and matching format.
        let status = unsafe { PdhGetFormattedCounterValue(counter, FORMAT, None, &mut value) };
        if status != 0 {
            report(reasons, &format!("{key:?}"), status);
            return None;
        }
        let result = number(&value);
        if result.is_none() {
            report(reasons, &format!("{key:?}"), value.CStatus);
        }
        result
    }

    pub(super) fn array(
        &mut self,
        key: Counter,
        reasons: &mut Vec<String>,
        visit: impl FnMut(&str, f64),
    ) {
        if let Some(&counter) = self.counters.get(&key)
            && let Err(status) = self.scratch.visit(counter, visit)
        {
            report(reasons, &format!("{key:?}"), status);
        }
    }
}

fn number(value: &PDH_FMT_COUNTERVALUE) -> Option<f64> {
    if !matches!(value.CStatus, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA) {
        return None;
    }
    // SAFETY: both PDH format calls request a double and return a valid CStatus.
    let n = unsafe { value.Anonymous.doubleValue };
    (n.is_finite() && n >= 0.0).then_some(n)
}

// PDH places the array and UTF-16 names into one caller-supplied allocation.
type Item = PDH_FMT_COUNTERVALUE_ITEM_W;
const _: () = assert!(align_of::<u64>() >= align_of::<Item>());
const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Default)]
struct Buffer {
    words: Vec<u64>,
    name: String,
}

impl Buffer {
    fn visit(
        &mut self,
        counter: PDH_HCOUNTER,
        mut visit: impl FnMut(&str, f64),
    ) -> Result<(), u32> {
        for _ in 0..3 {
            let capacity = self.words.len() * size_of::<u64>();
            let mut bytes = capacity as u32;
            let mut count = 0;
            let ptr = (capacity != 0).then_some(self.words.as_mut_ptr().cast::<Item>());
            // SAFETY: ptr is null for sizing or aligned and writable for exactly 'bytes'.
            // This query owns the counter throughout the call.
            let status = unsafe {
                PdhGetFormattedCounterArrayW(counter, FORMAT, &mut bytes, &mut count, ptr)
            };
            if status == PDH_MORE_DATA {
                if capacity != 0 {
                    // The size returned on a short nonempty buffer can be unreliable.
                    self.words.clear();
                } else if bytes == 0 || bytes as usize > MAX_BYTES {
                    return Err(PDH_MORE_DATA);
                } else {
                    self.words
                        .resize((bytes as usize).div_ceil(size_of::<u64>()), 0);
                }
                continue;
            }
            if status != 0 {
                return Err(status);
            }
            let used = bytes as usize;
            if used > capacity || count as usize > used / size_of::<Item>() {
                return Err(PDH_INVALID_DATA);
            }
            let base = self.words.as_ptr();
            // SAFETY: count fits in the initialized, aligned storage just populated
            // by PDH. Neither the closure nor the name scratch can mutate this storage.
            let items = unsafe { std::slice::from_raw_parts(base.cast::<Item>(), count as usize) };
            for item in items {
                let Some(value) = number(&item.FmtValue) else {
                    continue;
                };
                let offset = (item.szName.0 as usize).wrapping_sub(base as usize);
                if offset < size_of_val(items) || offset >= used || !offset.is_multiple_of(2) {
                    return Err(PDH_INVALID_DATA);
                }
                // SAFETY: the validated byte offset is UTF-16 aligned, and the
                // maximum length is bounded by the remaining bytes in this buffer.
                let tail = unsafe {
                    std::slice::from_raw_parts(
                        base.cast::<u16>().add(offset / 2),
                        (used - offset) / 2,
                    )
                };
                let end = tail
                    .iter()
                    .position(|&unit| unit == 0)
                    .ok_or(PDH_INVALID_DATA)?;
                self.name.clear();
                self.name.extend(
                    char::decode_utf16(tail[..end].iter().copied())
                        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)),
                );
                visit(&self.name, value);
            }
            return Ok(());
        }
        Err(PDH_MORE_DATA)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Performance::PDH_FMT_COUNTERVALUE_0;

    #[test]
    fn require_valid_status_and_finite_nonnegative_measurements() {
        let read = |status, value| {
            number(&PDH_FMT_COUNTERVALUE {
                CStatus: status,
                Anonymous: PDH_FMT_COUNTERVALUE_0 { doubleValue: value },
            })
        };
        assert_eq!(read(0, 0.), Some(0.));
        assert_eq!(read(1, 650.), Some(650.));
        assert_eq!(read(PDH_INVALID_DATA, 0.), None);
        for invalid in [f64::NAN, f64::INFINITY, -1.] {
            assert_eq!(read(0, invalid), None);
        }
    }

    #[test]
    fn repeated_errors_are_reported_once_per_counter() {
        let mut reasons = Vec::new();
        for key in ["Cores", "Cores", "Disk", "Disk"] {
            report(&mut reasons, key, PDH_INVALID_DATA);
        }
        assert_eq!(reasons.len(), 2);
    }
}
