//! Local Event Viewer slices. Only app-owned jump files are eligible for expiry.
#[cfg(windows)]
mod windows_export;
#[cfg(windows)]
pub use windows_export::{EventSliceError, export_event_slice_evtx};

/// Channel selectors must remain a single argument. No substitution,
/// quotes, control characters, wildcards, device paths or extra switches.
pub fn valid_channel(channel: &str) -> bool {
    channel.split('/').all(|part| {
        !part.is_empty()
            && part.trim() == part
            && part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b' '))
    })
}

pub fn build_event_xpath(record_id: u64, radius: u64) -> String {
    if radius == 0 {
        format!("*[System[EventRecordID={record_id}]]")
    } else {
        let min = record_id.saturating_sub(radius);
        let max = record_id.saturating_add(radius);
        format!("*[System[EventRecordID>={min} and EventRecordID<={max}]]")
    }
}

/// The native shells accept ordinary DOS/UNC names. Do not turn a verbatim
/// UNC path into a relative path by just removing the four-character prefix.
pub fn strip_extended_prefix(path: &str) -> String {
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(path).to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xpath_centres_on_record_ids_and_saturates_both_ends() {
        assert_eq!(build_event_xpath(0, 0), "*[System[EventRecordID=0]]");
        assert_eq!(build_event_xpath(124, 0), "*[System[EventRecordID=124]]");
        assert_eq!(
            build_event_xpath(0, 5),
            "*[System[EventRecordID>=0 and EventRecordID<=5]]"
        );
        assert_eq!(
            build_event_xpath(3, 5),
            "*[System[EventRecordID>=0 and EventRecordID<=8]]"
        );
        assert_eq!(
            build_event_xpath(41, 5),
            "*[System[EventRecordID>=36 and EventRecordID<=46]]"
        );
        assert_eq!(
            build_event_xpath(u64::MAX, u64::MAX),
            "*[System[EventRecordID>=0 and EventRecordID<=18446744073709551615]]"
        );
    }

    #[test]
    fn accepts_channel_names_but_disallows_switches_and_metacharacters() {
        for name in [
            "System",
            "Setup",
            "Windows PowerShell",
            "Microsoft-Windows-Kernel-PnP/Configuration",
            "A_1/Two Words",
        ] {
            assert!(valid_channel(name), "{name}");
        }
        for bad in [
            "",
            " ",
            "/c:System",
            "/x",
            "A//B",
            "System /x",
            "System&calc",
            "A|B",
            "A>B",
            "A%B",
            "foo.bar",
            "A\0B",
            "A\tB",
            "A\nB",
            "A\"B",
            "A'B",
            r"A\B",
            "A＊B",
            "A;B",
        ] {
            assert!(!valid_channel(bad), "{bad:?}");
        }
    }

    #[test]
    fn strips_only_verbatim_prefixes_without_losing_unicode_or_unc_root() {
        assert_eq!(
            strip_extended_prefix(r"\\?\D:\事件 跳轉\a.evtx"),
            r"D:\事件 跳轉\a.evtx"
        );
        assert_eq!(
            strip_extended_prefix(r"\\?\UNC\server\share\a.evtx"),
            r"\\server\share\a.evtx"
        );
        assert_eq!(strip_extended_prefix(r"C:\Temp\a.evtx"), r"C:\Temp\a.evtx");
    }
}
