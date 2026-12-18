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
    diag_model::builtin_known_errors_index()
        .bugcheck(code)
        .map(|rule| rule.title.as_str())
}

#[cfg(any(windows, test))]
fn live_dump_name(code: u32) -> Option<&'static str> {
    diag_model::builtin_known_errors_index()
        .live_dump(code)
        .map(|rule| rule.title.as_str())
}

#[cfg(test)]
mod tests;
