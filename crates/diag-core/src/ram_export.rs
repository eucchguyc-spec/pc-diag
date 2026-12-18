//! Standalone reports for the built-in Windows memory test only. The native
//! format is deliberately distinct from an external UEFI TestResult message.
mod html;
#[cfg(test)]
mod tests;
mod xml;

use crate::PortablePaths;
use diag_model::{PatternStat, RamPatternId, RamSuitePreset, RamTestReport};
use std::{
    fmt::{self, Display, Formatter},
    io::{self, Write},
    path::Path,
};

pub(crate) const LIMITATION: &str = "Windows user mode tests only the allocated virtual memory. Cache eviction cannot guarantee a physical DRAM access. Offsets do not identify physical addresses or DIMMs.";
pub(crate) const ECC: &str = "DDR5 On-Die ECC can correct single-bit errors internally without reporting them to Windows. Zero reported errors does not rule out internal faults.";
const CACHED: &str = "Kept Cached (By Design)";
const HAMMER: &str = "Best-effort virtual-address simulation (non-bare-metal)";

pub(crate) fn pattern_note(stat: &PatternStat) -> String {
    let rule = match stat.pattern_id {
        RamPatternId::CacheCoherencyContention => CACHED,
        RamPatternId::RowHammerBestEffort => HAMMER,
        _ => return stat.note.clone(),
    };
    if stat.note.trim().is_empty() {
        rule.into()
    } else if stat.note.contains(rule) {
        stat.note.clone()
    } else {
        format!("{rule} · {}", stat.note)
    }
}

pub(crate) fn suite_name(suite: &RamSuitePreset) -> &'static str {
    match suite {
        RamSuitePreset::Quick => "Quick",
        RamSuitePreset::Standard => "Standard",
        RamSuitePreset::Extended => "Extended",
        RamSuitePreset::Custom { .. } => "Custom",
    }
}

// Only text nodes receive arbitrary values. XML 1.0 disallows most control
// characters even when encoded as character references.
struct Esc<'a>(&'a str);
impl Display for Esc<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        use fmt::Write;
        for c in self.0.chars() {
            match c {
                '&' => f.write_str("&amp;")?,
                '<' => f.write_str("&lt;")?,
                '>' => f.write_str("&gt;")?,
                '"' => f.write_str("&quot;")?,
                '\'' => f.write_str("&#39;")?,
                c if crate::memtest86_import::xml_char(c) => f.write_char(c)?,
                _ => f.write_char('\u{fffd}')?,
            }
        }
        Ok(())
    }
}

pub fn export_ram_report_html(report: &RamTestReport, path: &Path) -> io::Result<()> {
    PortablePaths::current()?.save(path, |out| html::render(out, report))
}

pub fn export_ram_report_xml(report: &RamTestReport, path: &Path) -> io::Result<()> {
    PortablePaths::current()?.save(path, |out| xml::render(out, report))
}
