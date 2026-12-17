//! File-backed crash evidence. Codes refer to Microsoft bug checks and live dumps.

#[cfg(any(windows, test))]
mod parse;
#[cfg(any(windows, test))]
mod scan;
#[cfg(any(windows, test))]
pub(crate) use scan::collect;
#[cfg(windows)]
pub(crate) use scan::collect_wer;

// https://learn.microsoft.com/windows-hardware/drivers/debugger/bug-check-code-reference2
// https://learn.microsoft.com/windows-hardware/drivers/debugger/kernel-live-dump-code-reference
pub(crate) fn bugcheck_name(code: u32) -> Option<&'static str> {
    Some(match code {
        0x0A => "IRQL_NOT_LESS_OR_EQUAL",
        0x1A => "MEMORY_MANAGEMENT",
        0x3B => "SYSTEM_SERVICE_EXCEPTION",
        0x9F => "DRIVER_POWER_STATE_FAILURE",
        0xEF => "CRITICAL_PROCESS_DIED",
        0x113 => "VIDEO_DXGKRNL_FATAL_ERROR",
        0x116 => "VIDEO_TDR_FAILURE",
        0x117 => "VIDEO_TDR_TIMEOUT_DETECTED",
        0x119 => "VIDEO_SCHEDULER_INTERNAL_ERROR",
        0x124 => "WHEA_UNCORRECTABLE_ERROR",
        0x133 => "DPC_WATCHDOG_VIOLATION",
        0x141 => "VIDEO_ENGINE_TIMEOUT_DETECTED",
        0x193 => "VIDEO_DXGKRNL_LIVEDUMP",
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
