//! WDDM fallback for drivers that do not expose global memory or load via a
//! vendor API. Aggregate process records by physical 3D engine before taking
//! the busiest engine. Never sum percentages across parallel engines.
use diag_model::GpuAdapterReport;
use std::collections::HashMap;
use windows::{
    Win32::System::Performance::*,
    core::{Owned, PCWSTR, w},
};

pub(super) struct Counters {
    query: Owned<PDH_HQUERY>,
    memory: Option<PDH_HCOUNTER>,
    engines: Option<PDH_HCOUNTER>,
    scratch: Vec<u64>,
}

type Item = PDH_FMT_COUNTERVALUE_ITEM_W;
const _: () = assert!(align_of::<u64>() >= align_of::<Item>());

impl Counters {
    pub(super) fn open() -> Option<Self> {
        let mut raw = PDH_HQUERY::default();
        // SAFETY: local realtime data source and valid out pointer.
        if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut raw) } != 0 || raw.is_invalid() {
            return None;
        }
        // SAFETY: exactly one owner of this query, which owns its counters.
        let query = unsafe { Owned::new(raw) };
        let add = |path: PCWSTR| {
            let mut h = PDH_HCOUNTER::default();
            // SAFETY: only terminated, static counter paths supplied below.
            (unsafe { PdhAddEnglishCounterW(*query, path, 0, &mut h) } == 0 && !h.is_invalid())
                .then_some(h)
        };
        let memory = add(w!(r"\GPU Adapter Memory(*)\Dedicated Usage"));
        let engines = add(w!(r"\GPU Engine(*)\Utilization Percentage"));
        (memory.is_some() || engines.is_some()).then_some(Self {
            query,
            memory,
            engines,
            scratch: Vec::new(),
        })
    }

    pub(super) fn fill(&mut self, reports: &mut [GpuAdapterReport]) {
        // SAFETY: query and its children are retained throughout collection.
        if unsafe { PdhCollectQueryData(*self.query) } != 0 {
            return;
        }
        let mut dedicated = HashMap::<u64, u64>::new();
        let mut gpu = HashMap::<(u64, u32, u32), f64>::new();
        if let Some(mem) = self.memory {
            let ok = self.array(mem, |name, n| {
                if let Some((luid, _, _)) = instance(name)
                    && n < u64::MAX as f64
                {
                    let total = dedicated.entry(luid).or_default();
                    *total = total.saturating_add(n as u64);
                }
            });
            if ok.is_none() {
                dedicated.clear();
            }
        }
        if let Some(engines) = self.engines {
            let ok = self.array(engines, |name, n| {
                if let Some((luid, physical, Some(engine))) = instance(name) {
                    *gpu.entry((luid, physical, engine)).or_default() += n;
                }
            });
            if ok.is_none() {
                gpu.clear();
            }
        }
        for report in reports {
            let Some(t) = &mut report.telemetry else {
                continue;
            };
            let Some(id) = hex(&report.luid) else {
                continue;
            };
            if t.vram_used_bytes.is_none() {
                t.vram_used_bytes = dedicated.get(&id).copied().filter(|n| *n != u64::MAX);
            }
            if t.gpu_load_pct.is_none() {
                t.gpu_load_pct = gpu
                    .iter()
                    .filter(|((l, _, _), _)| *l == id)
                    .map(|(_, load)| load.min(100.).round() as u32)
                    .max();
            }
        }
    }

    fn array(&mut self, h: PDH_HCOUNTER, mut visit: impl FnMut(&str, f64)) -> Option<()> {
        for _ in 0..3 {
            let cap = size_of_val(self.scratch.as_slice());
            let mut bytes = cap as u32;
            let mut count = 0;
            let ptr = (cap != 0).then_some(self.scratch.as_mut_ptr().cast::<Item>());
            // SAFETY: this query owns h. Storage is u64-aligned for ITEM and
            // has the given byte capacity. Null is a sizing request.
            let status = unsafe {
                PdhGetFormattedCounterArrayW(h, PDH_FMT_DOUBLE, &mut bytes, &mut count, ptr)
            };
            let size = bytes as usize;
            if status == PDH_MORE_DATA {
                if cap != 0 {
                    self.scratch.clear();
                } else if (1..=16_777_216).contains(&size) {
                    self.scratch.resize(size.div_ceil(8), 0);
                } else {
                    return None;
                }
                continue;
            }
            if status != 0 || size > cap || count as usize > size / size_of::<Item>() {
                return None;
            }
            let base = self.scratch.as_ptr();
            // SAFETY: the returned array fits this live, aligned allocation.
            let items = unsafe { std::slice::from_raw_parts(base.cast::<Item>(), count as usize) };
            for item in items {
                if !matches!(
                    item.FmtValue.CStatus,
                    PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA
                ) {
                    continue;
                }
                // SAFETY: requested DOUBLE and checked this item's CStatus.
                let value = unsafe { item.FmtValue.Anonymous.doubleValue };
                if !value.is_finite() || value < 0. {
                    continue;
                }
                let offset = item.szName.0.addr().checked_sub(base.addr())?;
                if offset < size_of_val(items) || offset >= size || !offset.is_multiple_of(2) {
                    return None;
                }
                // SAFETY: rebase a checked offset on our own allocation. Only
                // read whole UTF-16 code units before the validated end.
                let tail = unsafe {
                    std::slice::from_raw_parts(
                        base.cast::<u16>().add(offset / 2),
                        (size - offset) / 2,
                    )
                };
                let len = tail.iter().position(|&w| w == 0)?;
                let name = String::from_utf16(tail.get(..len)?).ok()?;
                visit(&name, value);
            }
            return Some(());
        }
        None
    }
}

fn hex(s: &str) -> Option<u64> {
    u64::from_str_radix(s.strip_prefix("0x").or_else(|| s.strip_prefix("0X"))?, 16).ok()
}

fn instance(s: &str) -> Option<(u64, u32, Option<u32>)> {
    let mut parts = s.split('_');
    let mut tag = parts.next()?;
    if tag.eq_ignore_ascii_case("pid") {
        parts.next()?.parse::<u32>().ok()?;
        tag = parts.next()?;
    }
    if !tag.eq_ignore_ascii_case("luid") {
        return None;
    }
    let hi = u32::try_from(hex(parts.next()?)?).ok()?;
    let lo = u32::try_from(hex(parts.next()?)?).ok()?;
    let id = (u64::from(hi) << 32) | u64::from(lo);
    if !parts.next()?.eq_ignore_ascii_case("phys") {
        return None;
    }
    let physical = parts.next()?.parse().ok()?;
    let Some(kind) = parts.next() else {
        return Some((id, physical, None));
    };
    if !kind.eq_ignore_ascii_case("eng") {
        return None;
    }
    let engine = parts.next()?.parse().ok()?;
    (parts.next()?.eq_ignore_ascii_case("engtype")
        && parts.next()?.eq_ignore_ascii_case("3D")
        && parts.next().is_none())
    .then_some((id, physical, Some(engine)))
}

#[test]
fn match_luids_and_3d_engine_only() {
    assert_eq!(
        instance("luid_0x00000002_0x00000001_phys_0"),
        Some((0x200000001, 0, None))
    );
    assert_eq!(
        instance("pid_32_luid_0x0_0x42_phys_1_eng_2_engtype_3D"),
        Some((66, 1, Some(2)))
    );
    assert!(instance("pid_32_luid_0x0_0x42_phys_1_eng_2_engtype_Copy").is_none());
    assert!(instance("luid_0x100000000_0x12_phys_1").is_none());
}
