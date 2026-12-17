//! Active revision as exposed by Windows. The BIOS version/date does not
//! itself establish the microcode revision running on the processor.
use diag_model::{MicrocodeAssessment, MicrocodeRiskLevel};
use windows::{
    Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RRF_RT_REG_QWORD, RegGetValueW,
    },
    core::w,
};

#[cfg(target_arch = "x86_64")]
pub(super) fn identity() -> (String, u32, bool) {
    use std::arch::x86_64::__cpuid;
    let id = __cpuid(0);
    let intel = [id.ebx, id.edx, id.ecx].map(u32::to_le_bytes).concat() == b"GenuineIntel";
    let signature = __cpuid(1).eax;
    let mut raw = Vec::new();
    if __cpuid(0x8000_0000).eax >= 0x8000_0004 {
        for leaf in 0x8000_0002..=0x8000_0004 {
            let a = __cpuid(leaf);
            raw.extend(
                [a.eax, a.ebx, a.ecx, a.edx]
                    .into_iter()
                    .flat_map(u32::to_le_bytes),
            );
        }
    }
    let brand = String::from_utf8_lossy(&raw);
    let name = brand.split('\0').next().unwrap_or_default().trim();
    let name = if name.is_empty() || name.chars().any(char::is_control) {
        "CPU"
    } else {
        name
    };
    (name.into(), signature, intel)
}
#[cfg(not(target_arch = "x86_64"))]
pub(super) fn identity() -> (String, u32, bool) {
    ("CPU".into(), 0, false)
}

pub(super) fn revision() -> Option<u32> {
    let mut data = [0u8; 8];
    let mut bytes = data.len() as u32;
    // SAFETY: static terminated names, read-only predefined key, fixed byte
    // array and separate count. A missing or oversized value is not decoded.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"),
            w!("Update Revision"),
            RRF_RT_REG_BINARY | RRF_RT_REG_DWORD | RRF_RT_REG_QWORD,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    }
    .ok()
    .ok()?;
    parse_revision(data.get(..bytes as usize)?)
}

fn parse_revision(data: &[u8]) -> Option<u32> {
    let low = u32::from_le_bytes(data.first_chunk().copied()?);
    let rev = match data.len() {
        4 => low,
        8 => {
            let high = u32::from_le_bytes(data.last_chunk().copied()?);
            match (low, high) {
                (0, n) | (n, 0) => n,
                _ => return None,
            }
        }
        _ => return None,
    };
    (!matches!(rev, 0 | u32::MAX)).then_some(rev)
}

fn desktop(name: &str) -> Option<bool> {
    for token in name.split_ascii_whitespace() {
        let Some(sku) = ["I5-", "I7-", "I9-"]
            .iter()
            .find_map(|prefix| token.strip_prefix(prefix))
        else {
            continue;
        };
        if !sku.starts_with("13") && !sku.starts_with("14") {
            continue;
        }
        if !sku.as_bytes().get(..5)?.iter().all(u8::is_ascii_digit) {
            return None;
        }
        return match sku.get(5..)? {
            "" | "K" | "F" | "KF" | "KS" | "T" => Some(true),
            "HX" | "H" | "U" | "P" | "HK" | "E" | "TE" => Some(false),
            _ => None,
        };
    }
    None
}

/// The numeric threshold only compares revisions within Intel's RPL B0
/// desktop branch. Intel's C0/H0 (06-bf-02/05) use a separate revision line.
/// https://github.com/intel/Intel-Linux-Processor-Microcode-Data-Files/releases
/// https://www.intel.com/content/www/us/en/support/articles/000102331/processors.html
pub fn assess_cpu_microcode(
    name: &str,
    signature: u32,
    intel: bool,
    revision: Option<u32>,
) -> MicrocodeAssessment {
    use MicrocodeRiskLevel::*;
    let revision = revision.filter(|v| !matches!(*v, 0 | u32::MAX));
    let revision_hex = revision
        .map(|n| format!("0x{n:08X}"))
        .unwrap_or_else(|| "N/A".into());
    let family = (signature >> 8) & 15;
    let model = ((signature >> 12) & 0xf0) | ((signature >> 4) & 15);
    let name = name.to_ascii_uppercase();
    let (risk_level, detail) = if !intel || family != 6 || !matches!(model, 0xb7 | 0xbf) {
        (NotApplicable, "0x129 threshold not applicable")
    } else if model == 0xbf {
        (
            NotApplicable,
            "06-BF revision series · 0x129 threshold not applicable",
        )
    } else if signature & 15 != 1 {
        (Unknown, "unconfirmed 06-B7 stepping")
    } else {
        match (desktop(&name), revision) {
            (Some(false), _) => (NotApplicable, "non-desktop SKU"),
            (None, _) => (Unknown, "unconfirmed 13th/14th Gen desktop SKU"),
            (Some(true), None) => (Unknown, "active revision unavailable"),
            (Some(true), Some(..0x129)) => (
                HighRiskPre0x129,
                "< 0x129 · Vmin voltage-limit update absent",
            ),
            (Some(true), Some(0x129..0x12f)) => {
                (Mitigated, ">= 0x129 · Intel recommends 0x12F or later")
            }
            (Some(true), Some(_)) => (Mitigated, ">= 0x12F · includes 0x129 mitigation"),
        }
    };
    MicrocodeAssessment {
        spec_note: format!("Microcode {revision_hex} ({detail})"),
        revision_hex,
        risk_level,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use MicrocodeRiskLevel::*;

    #[test]
    fn intel_registry_revision_accepts_dword_and_both_binary_layouts() {
        assert_eq!(parse_revision(&[0x29, 1, 0, 0]), Some(0x129));
        assert_eq!(parse_revision(&[0, 0, 0, 0, 0x2b, 1, 0, 0]), Some(0x12b));
        assert_eq!(parse_revision(&[0x3e, 0, 0, 0, 0, 0, 0, 0]), Some(0x3e));
        for data in [&[0u8; 8][..], &[0xff; 4], &[0; 2], &[1; 8]] {
            assert!(parse_revision(data).is_none())
        }
    }

    #[test]
    fn only_known_raptor_lake_desktops_use_the_129_threshold() {
        let assess =
            |name, signature, rev| assess_cpu_microcode(name, signature, true, rev).risk_level;
        for name in [
            "13th Gen Intel(R) Core(TM) i7-13700KF",
            "Intel(R) Core(TM) i9-14900KS",
            "Intel Core i5-13600K",
        ] {
            assert_eq!(assess(name, 0xb0671, Some(0x128)), HighRiskPre0x129);
            assert_eq!(assess(name, 0xb0671, Some(0x129)), Mitigated);
            assert_eq!(assess(name, 0xb0671, Some(0x12f)), Mitigated);
            assert_eq!(assess(name, 0xb0671, None), Unknown);
        }
        assert_eq!(
            assess("12th Gen Intel(R) Core(TM) i7-12700KF", 0x90672, Some(0x3e)),
            NotApplicable
        );
        assert_eq!(
            assess("Intel Core i9-14900HX", 0xb0671, Some(0x125)),
            NotApplicable
        );
        assert_eq!(
            assess("Intel Core i5-13400F", 0xb06f2, Some(0x3e)),
            NotApplicable
        );
        assert_eq!(assess("CPU", 0xb0671, Some(0x125)), Unknown);
        assert_eq!(
            assess_cpu_microcode("AMD", 0xb0671, false, Some(0x125)).risk_level,
            NotApplicable
        );
    }
}
