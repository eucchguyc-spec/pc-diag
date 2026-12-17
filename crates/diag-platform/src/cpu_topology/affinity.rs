use super::invalid;
use std::{io, marker::PhantomData};
use windows::Win32::System::{
    SystemInformation::GROUP_AFFINITY,
    Threading::{
        GetCurrentProcessorNumberEx, GetCurrentThread, GetThreadGroupAffinity,
        SetThreadAffinityMask, SetThreadGroupAffinity,
    },
};

/// Thread-affine guard: only a worker's own pseudo-handle may be changed.
/// Dedicated worker threads exit after use, including on a restore failure.
#[must_use]
pub struct AffinityGuard {
    previous: GROUP_AFFINITY,
    _thread: PhantomData<*mut ()>,
}

impl Drop for AffinityGuard {
    fn drop(&mut self) {
        // SAFETY: this !Send guard owns the previous group and mask, on the
        // same thread that captured them. The record has no borrowed fields.
        let _ = unsafe { SetThreadGroupAffinity(GetCurrentThread(), &self.previous, None) };
    }
}

/// Pin a worker to one logical processor, never a process-wide affinity.
pub fn pin(group: u16, logical: u32) -> io::Result<AffinityGuard> {
    let bit = 1usize
        .checked_shl(logical)
        .ok_or_else(|| invalid("CPU:LogicalIndex"))?;
    let mut previous = GROUP_AFFINITY::default();
    // SAFETY: pseudo-handle for caller and a live, aligned SDK output record.
    let thread = unsafe { GetCurrentThread() };
    // SAFETY: previous is exclusively writable, thread remains alive.
    if !unsafe { GetThreadGroupAffinity(thread, &mut previous) }.as_bool() {
        return Err(io::Error::last_os_error());
    }
    let guard = AffinityGuard {
        previous,
        _thread: PhantomData,
    };
    if previous.Group != group {
        let desired = GROUP_AFFINITY {
            Group: group,
            Mask: bit,
            ..Default::default()
        };
        // SAFETY: GetThreadGroupAffinity captured prior state. Only the
        // calling thread is targeted and the bit index was bounds checked.
        if !unsafe { SetThreadGroupAffinity(thread, &desired, None) }.as_bool() {
            return Err(io::Error::last_os_error());
        }
    }
    // SAFETY: nonzero single bit in the verified group; access is to the
    // current thread and every return path restores the original affinity.
    if unsafe { SetThreadAffinityMask(thread, bit) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: windows-rs supplies the return buffer. Verify placement before
    // using CPUID or assigning a result to this core.
    let actual = unsafe { GetCurrentProcessorNumberEx() };
    if actual.Group != group || u32::from(actual.Number) != logical {
        return Err(invalid("CPU:AffinityMismatch"));
    }
    Ok(guard)
}

#[cfg(target_arch = "x86_64")]
pub(super) fn apic(group: u16, logical: u32) -> Option<u32> {
    use std::arch::x86_64::{__cpuid, __cpuid_count};
    let _bound = pin(group, logical).ok()?;
    let limit = __cpuid(0).eax;
    // Intel SDM CPUID leaves 1Fh/Bh report the current 32-bit x2APIC ID.
    for leaf in [0x1f, 0x0b] {
        if limit >= leaf {
            let first = __cpuid_count(leaf, 0);
            if first.ebx & 0xffff != 0 && first.ecx & 0xff00 != 0 {
                return Some(first.edx);
            }
        }
    }
    if __cpuid(0x8000_0000).eax >= 0x8000_001e && __cpuid(0x8000_0001).ecx & (1 << 22) != 0 {
        return Some(__cpuid(0x8000_001e).eax);
    }
    let id = __cpuid(1);
    (id.edx & (1 << 9) != 0).then_some(id.ebx >> 24)
}
#[cfg(not(target_arch = "x86_64"))]
pub(super) fn apic(_: u16, _: u32) -> Option<u32> {
    None
}

#[test]
fn out_of_range_bits_are_rejected_before_affinity_changes() {
    assert!(pin(0, usize::BITS).is_err());
    assert!(pin(0, u32::MAX).is_err());
}
