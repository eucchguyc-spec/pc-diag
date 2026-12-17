//! Infer large GPU apertures from allocated resources. This measures a live
//! window, not PCI capability bits or the GPU's dedicated memory size.
use super::*;
use std::mem::offset_of;

#[derive(Default)]
struct Apertures {
    largest: Option<u64>,
    enabled: Option<bool>,
    incomplete: bool,
}

impl Apertures {
    fn add(&mut self, vram: u64, window: CmResult<Option<u64>>) {
        let Ok(window) = window else {
            self.incomplete = true;
            return;
        };
        self.largest = self.largest.max(window);
        let qualifies =
            window.is_some_and(|bytes| bytes >= 2 << 30 || (vram > 0 && bytes >= vram.div_ceil(2)));
        self.enabled = Some(self.enabled.unwrap_or(false) || qualifies);
    }

    fn status(&self) -> Option<bool> {
        // A failed read cannot disprove a qualifying window seen elsewhere.
        self.enabled.filter(|&yes| yes || !self.incomplete)
    }
}

pub(super) fn collect(report: &mut PlatformReport, adapters: &[GpuAdapterReport]) {
    let mut windows = Apertures::default();
    for gpu in adapters
        .iter()
        .filter(|gpu| gpu.is_discrete && !gpu.is_software)
    {
        let result = gpu
            .instance_id
            .as_deref()
            .ok_or(CR_INVALID_DEVICE_ID)
            .and_then(locate)
            .and_then(largest_window);
        if let Err(code) = result {
            report_error(report, &format!("GpuBAR[{}]", gpu.adapter_index), code);
        }
        windows.add(gpu.vram_dedicated_bytes, result);
    }
    report.flags.gpu_large_bar_bytes = windows.largest;
    report.flags.resizable_bar = windows.status();
}

struct LogConfig(usize);
struct Descriptor(usize);

impl Drop for LogConfig {
    fn drop(&mut self) {
        // SAFETY: owning handle from CM_Get_First_Log_Conf. Free the handle
        // only, never alter the device's allocated configuration.
        let _ = unsafe { CM_Free_Log_Conf_Handle(self.0) };
    }
}
impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: unique handle returned by CM_Get_Next_Res_Des.
        let _ = unsafe { CM_Free_Res_Des_Handle(self.0) };
    }
}

fn largest_window(node: u32) -> CmResult<Option<u64>> {
    let mut config = 0;
    // SAFETY: live local devnode and one writable handle.
    check(unsafe { CM_Get_First_Log_Conf(Some(&mut config), node, ALLOC_LOG_CONF) })?;
    let config = LogConfig(config);
    let mut current: Option<Descriptor> = None;
    let mut largest = None;
    loop {
        let mut next = 0;
        let mut kind = ResType_None;
        let previous = current.as_ref().map_or(config.0, |d| d.0);
        // SAFETY: first pass uses the configuration, subsequent passes use
        // the previous descriptor, both owned and live throughout the call.
        let status =
            unsafe { CM_Get_Next_Res_Des(&mut next, previous, ResType_All, Some(&mut kind), 0) };
        if status == CR_NO_MORE_RES_DES {
            return Ok(largest);
        }
        check(status)?;
        let next = Descriptor(next);
        if kind == ResType_Mem || kind == ResType_MemLarge {
            largest = largest.max(read_window(&next, kind)?);
        }
        current = Some(next);
    }
}

fn read_window(descriptor: &Descriptor, kind: CM_RESTYPE) -> CmResult<Option<u64>> {
    let mut bytes = 0;
    // SAFETY: live descriptor, writable size in bytes.
    check(unsafe { CM_Get_Res_Des_Data_Size(&mut bytes, descriptor.0, 0) })?;
    if !(size_of::<MEM_DES>()..=1024 * 1024).contains(&(bytes as usize)) {
        return Err(CR_INVALID_DATA);
    }
    let mut data = vec![0u8; bytes as usize];
    // SAFETY: the query above returned exactly this buffer length.
    check(unsafe { CM_Get_Res_Des_Data(descriptor.0, data.as_mut_ptr().cast(), bytes, 0) })?;
    decode(&data, kind)
}

// Both packed SDK headers have the same allocation fields. Their trailing
// requirements arrays differ and are irrelevant to ALLOC_LOG_CONF.
const _: () = {
    assert!(size_of::<MEM_DES>() == size_of::<MEM_LARGE_DES>());
    assert!(offset_of!(MEM_DES, MD_Alloc_Base) == offset_of!(MEM_LARGE_DES, MLD_Alloc_Base));
    assert!(offset_of!(MEM_DES, MD_Alloc_End) == offset_of!(MEM_LARGE_DES, MLD_Alloc_End));
    assert!(offset_of!(MEM_DES, MD_Flags) == offset_of!(MEM_LARGE_DES, MLD_Flags));
};

fn decode(data: &[u8], kind: CM_RESTYPE) -> CmResult<Option<u64>> {
    if data.len() < size_of::<MEM_DES>() {
        return Err(CR_INVALID_DATA);
    }
    // SAFETY: checked length, packed header contains only integer fields,
    // and no reference into potentially unaligned bytes escapes this read.
    let header = unsafe { data.as_ptr().cast::<MEM_DES>().read_unaligned() };
    let (start, end) = (header.MD_Alloc_Base, header.MD_Alloc_End);
    let length = end
        .checked_sub(start)
        .and_then(|difference| difference.checked_add(1))
        .ok_or(CR_INVALID_DATA)?;
    // A bridge window is not a GPU BAR. A normal Mem descriptor above 4 GiB
    // is also a 64-bit allocation; MemLarge is not the only representation.
    let high = kind == ResType_MemLarge || end > u64::from(u32::MAX);
    Ok((high && header.MD_Flags.0 & fMD_WINDOW_DECODE.0 == 0).then_some(length))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory(start: u64, end: u64, flags: u32) -> [u8; 32] {
        let mut buffer = [0u8; 32];
        buffer[8..16].copy_from_slice(&start.to_le_bytes());
        buffer[16..24].copy_from_slice(&end.to_le_bytes());
        buffer[24..28].copy_from_slice(&flags.to_le_bytes());
        buffer
    }

    #[test]
    fn allocated_end_is_inclusive_and_bridge_windows_are_excluded() {
        let start = 16_u64 << 30;
        let end = start + (8 << 30) - 1;
        for kind in [ResType_Mem, ResType_MemLarge] {
            assert_eq!(
                decode(&memory(start, end, fMD_MEMORY_BAR.0), kind),
                Ok(Some(8 << 30))
            );
            assert_eq!(
                decode(&memory(start, end, fMD_WINDOW_DECODE.0), kind),
                Ok(None)
            );
        }
        assert_eq!(
            decode(&memory(0, u32::MAX.into(), 0), ResType_Mem),
            Ok(None)
        );
        assert!(decode(&[0; 16], ResType_Mem).is_err());
        assert!(decode(&memory(end, start, 0), ResType_Mem).is_err());
        assert!(decode(&memory(0, u64::MAX, 0), ResType_MemLarge).is_err());
    }

    #[test]
    fn size_threshold_uses_own_gpu_vram_and_never_sums_windows() {
        let mut state = Apertures::default();
        assert_eq!(state.status(), None);
        state.add(0, Ok(Some(1 << 30)));
        state.add(8 << 30, Ok(Some(1 << 30)));
        assert_eq!(state.status(), Some(false));
        assert_eq!(state.largest, Some(1 << 30));
        state.add(0, Err(CR_ACCESS_DENIED));
        assert_eq!(state.status(), None);
        state.add(2 << 30, Ok(Some(1 << 30)));
        assert_eq!(state.status(), Some(true));
        state.add(24 << 30, Ok(Some(256 << 20)));
        assert_eq!(state.status(), Some(true));
        let mut large = Apertures::default();
        large.add(24 << 30, Ok(Some(2 << 30)));
        assert_eq!(large.status(), Some(true));
    }

    #[test]
    fn no_discrete_gpu_or_missing_id_keeps_bar_unknown() {
        let mut report = PlatformReport::default();
        collect(&mut report, &[GpuAdapterReport::default()]);
        assert_eq!(report.flags.resizable_bar, None);
        assert!(report.warnings.is_empty());
        collect(
            &mut report,
            &[GpuAdapterReport {
                is_discrete: true,
                ..Default::default()
            }],
        );
        assert_eq!(report.flags.resizable_bar, None);
        assert_eq!(report.warnings.len(), 1);
    }
}
