//! Passive power plan and per-device evidence. Missing policy values are unknown.
use diag_model::{PowerAuditItem as Item, PowerRiskLevel as Risk};
use windows::{
    Win32::{
        Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree},
        System::{
            Power::{PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex},
            Registry::{HKEY, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW},
            SystemServices::{GUID_PCIEXPRESS_ASPM_POLICY, GUID_PCIEXPRESS_SETTINGS_SUBGROUP},
        },
    },
    core::{GUID, PCWSTR, w},
};

const USB_GROUP: GUID = GUID::from_u128(0x2a737441_1930_4402_8d77_b2bebba308a3);
const USB_SUSPEND: GUID = GUID::from_u128(0x48e6b7a6_50f5_4782_a5d4_53bb8f07e226);

pub(super) fn dword(key: HKEY, subkey: PCWSTR, value: PCWSTR) -> Option<u32> {
    let mut data = 0u32;
    let mut len = size_of::<u32>() as u32;
    // SAFETY: caller supplies a borrowed registry handle and static, terminated names.
    // The output buffer is a DWORD, and the API rejects other registry types.
    let status = unsafe {
        RegGetValueW(
            key,
            subkey,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut data).cast()),
            Some(&mut len),
        )
    };
    (status == ERROR_SUCCESS && len == size_of::<u32>() as u32).then_some(data)
}

fn active_scheme() -> Option<GUID> {
    let mut raw = std::ptr::null_mut();
    // SAFETY: writable out-parameter for the allocated active plan GUID.
    if unsafe { PowerGetActiveScheme(None, &mut raw) } != ERROR_SUCCESS || raw.is_null() {
        return None;
    }
    // SAFETY: the successful call guarantees one initialized GUID. Copy before releasing.
    let guid = unsafe { *raw };
    // SAFETY: PowerGetActiveScheme transfers a single LocalFree allocation to us.
    let _ = unsafe { LocalFree(Some(HLOCAL(raw.cast()))) };
    Some(guid)
}

fn values(scheme: Option<&GUID>, group: &GUID, option: &GUID) -> [Option<u32>; 2] {
    let Some(scheme) = scheme else {
        return [None; 2];
    };
    let (mut ac, mut dc) = (0, 0);
    // SAFETY: the three GUIDs live through the call; ac is writable.
    let mains =
        unsafe { PowerReadACValueIndex(None, Some(scheme), Some(group), Some(option), &mut ac) };
    // SAFETY: same read-only request for the independent battery value.
    let battery =
        unsafe { PowerReadDCValueIndex(None, Some(scheme), Some(group), Some(option), &mut dc) };
    [
        (mains == ERROR_SUCCESS).then_some(ac),
        (battery == 0).then_some(dc),
    ]
}

fn item(key: &str, label: &str, value: String, risk: Risk, note: &str) -> Item {
    Item {
        key: key.into(),
        label: label.into(),
        current_value: value,
        risk_level: risk,
        explanation: if key == "device_power" && risk == Risk::Unknown {
            "未能完整讀取 PnPCapabilities，缺值不當作允許關閉。"
        } else if risk == Risk::Unknown {
            "資料不足或無法讀取，未判定設定是否有風險。"
        } else {
            note
        }
        .into(),
    }
}

fn plan(aspm: bool, indexes: [Option<u32>; 2]) -> Item {
    let [ac, dc] = indexes.map(|v| match (aspm, v) {
        (true, Some(0)) => ("Off", Risk::Ok),
        (true, Some(1)) => ("Moderate", Risk::Warning),
        (true, Some(2)) => ("Maximum", Risk::Warning),
        (false, Some(0)) => ("Disabled", Risk::Ok),
        (false, Some(1)) => ("Enabled", Risk::Warning),
        _ => ("Unknown", Risk::Unknown),
    });
    let level = match (ac.1, dc.1) {
        (Risk::Warning, _) | (_, Risk::Warning) => Risk::Warning,
        (Risk::Ok, Risk::Ok) => Risk::Ok,
        _ => Risk::Unknown,
    };
    let text = format!("AC {} · DC {}", ac.0, dc.0);
    if aspm {
        item(
            "pcie_aspm",
            "PCIe 連結狀態電源管理",
            text,
            level,
            "PCIe 省電可能影響有線及無線網卡喚醒，可對照睡眠或閒置後的失聯時間。",
        )
    } else {
        item(
            "usb_selective_suspend",
            "USB 選擇性暫停",
            text,
            level,
            "藍牙經 USB 連接時，可核對閒置後是否無法喚醒。",
        )
    }
}

fn fast_startup(enabled: Option<u32>) -> Item {
    let (label, risk) = match enabled {
        Some(1) => ("Enabled", Risk::Warning),
        Some(0) => ("Disabled", Risk::Ok),
        _ => ("Unknown", Risk::Unknown),
    };
    item(
        "fast_startup",
        "Windows 快速啟動",
        label.into(),
        risk,
        "快速啟動會保留部分驅動狀態，可比較 Intel／MediaTek 無線裝置在關機後與重新啟動後的差異。",
    )
}

fn device_power(devices: &[(String, Option<u32>)]) -> Item {
    let mut known = 0;
    let mut permitted = 0;
    let details = devices
        .iter()
        .map(|(name, flags)| {
            let state = match flags {
                Some(bits) => {
                    known += 1;
                    if bits & 0x10 == 0 {
                        permitted += 1;
                        "允許"
                    } else {
                        "不允許"
                    }
                }
                None => "Unknown",
            };
            match flags {
                Some(bits) => format!("{name} {state} (0x{bits:X})"),
                None => format!("{name} {state}"),
            }
        })
        .collect::<Vec<_>>();
    let risk = if permitted > 0 {
        Risk::Warning
    } else if known == 0 || known < devices.len() {
        Risk::Unknown
    } else {
        Risk::Ok
    };
    let value = if details.is_empty() {
        "N/A".into()
    } else {
        details.join(" · ")
    };
    item(
        "device_power",
        "允許關閉裝置省電",
        value,
        risk,
        "依 PnPCapabilities 0x10 推估。個別驅動可能自行管理電源。",
    )
}

fn bluetooth(start: &str) -> Item {
    let risk = match start {
        "Disabled" => Risk::Warning,
        "Automatic" | "Manual" | "System" | "Boot" => Risk::Ok,
        _ => Risk::Unknown,
    };
    item(
        "bthserv",
        "藍牙支援服務",
        start.into(),
        risk,
        "停用 bthserv 會影響藍牙裝置探索及配對。手動觸發啟動可以是正常設定。",
    )
}

pub(super) fn lan(
    name: &str,
    switches: [Option<u32>; 6],
    flags: Option<u32>,
) -> (Option<bool>, [Item; 2]) {
    let enabled = |values: &[Option<u32>]| {
        let mut values = values.iter().flatten().peekable();
        values.peek()?;
        Some(values.any(|v| *v != 0))
    };
    let names = [
        "EEE",
        "*EEE",
        "EEELinkAdvertisement",
        "EnableGreenEthernet",
        "GigaLite",
        "PowerSavingMode",
    ];
    let fields = names
        .into_iter()
        .zip(switches)
        .filter_map(|(key, v)| Some(format!("{key}={}", v?)))
        .collect::<Vec<_>>();
    let power = item(
        "lan_eee",
        &format!("LAN · EEE / Green Ethernet · {name}"),
        if fields.is_empty() {
            "Unknown".into()
        } else {
            fields.join(" · ")
        },
        match enabled(&switches) {
            Some(true) => Risk::Warning,
            Some(false) => Risk::Ok,
            None => Risk::Unknown,
        },
        "Intel I225/I226-V 或 Realtek 2.5G 網卡如有間歇斷流或跳 Ping，可逐項比較關閉已啟用的省電功能前後差異。",
    );
    let mut pnp = device_power(&[(name.into(), flags)]);
    pnp.key = "lan_pnp_capabilities".into();
    pnp.label = "LAN · PnPCapabilities".into();
    // Green Ethernet and GigaLite warrant inspection, but neither proves EEE.
    (enabled(&switches[..3]), [power, pnp])
}

pub(super) fn audit(devices: &[(String, Option<u32>)], service_start: &str) -> Vec<Item> {
    let scheme = active_scheme();
    let hiberboot = dword(
        HKEY_LOCAL_MACHINE,
        w!("SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Power"),
        w!("HiberbootEnabled"),
    );
    vec![
        plan(
            true,
            values(
                scheme.as_ref(),
                &GUID_PCIEXPRESS_SETTINGS_SUBGROUP,
                &GUID_PCIEXPRESS_ASPM_POLICY,
            ),
        ),
        plan(false, values(scheme.as_ref(), &USB_GROUP, &USB_SUSPEND)),
        device_power(devices),
        fast_startup(hiberboot),
        bluetooth(service_start),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wired_savings_require_an_observed_switch() {
        let (eee, details) = lan("2.5G", [None; 6], None);
        assert!(eee.is_none());
        assert!(details.iter().all(|d| d.risk_level == Risk::Unknown));
        for i in 0..6 {
            let mut switches = [None; 6];
            switches[i] = Some(1);
            let (eee, items) = lan("2.5G", switches, Some(0));
            assert_eq!(eee, (i < 3).then_some(true));
            assert!(items.iter().all(|x| x.risk_level == Risk::Warning));
        }
        let (eee, details) = lan("2.5G", [Some(0); 6], Some(0x18));
        assert_eq!(eee, Some(false));
        assert!(details.iter().all(|d| d.risk_level == Risk::Ok));
    }
    #[test]
    fn missing_or_partial_values_do_not_turn_into_pass_or_warning() {
        assert_eq!(fast_startup(None).risk_level, Risk::Unknown);
        assert_eq!(fast_startup(Some(2)).risk_level, Risk::Unknown);
        assert_eq!(device_power(&[]).risk_level, Risk::Unknown);
        assert_eq!(
            device_power(&[("Wi-Fi".into(), None)]).risk_level,
            Risk::Unknown
        );
        assert_eq!(plan(true, [None, Some(0)]).risk_level, Risk::Unknown);
        assert_eq!(bluetooth("Unknown").risk_level, Risk::Unknown);
    }

    #[test]
    fn inspect_both_supply_modes_power_flags_fast_start_and_service() {
        assert_eq!(plan(true, [Some(1), Some(0)]).risk_level, Risk::Warning);
        assert_eq!(plan(true, [Some(0), Some(2)]).risk_level, Risk::Warning);
        assert_eq!(plan(false, [None, Some(1)]).risk_level, Risk::Warning);
        assert_eq!(plan(false, [Some(0), Some(0)]).risk_level, Risk::Ok);
        assert_eq!(
            device_power(&[("Hub".into(), Some(0x18))]).risk_level,
            Risk::Ok
        );
        assert_eq!(
            device_power(&[("Hub".into(), Some(0x10)), ("BT".into(), Some(0x08))]).risk_level,
            Risk::Warning
        );
        assert_eq!(fast_startup(Some(1)).risk_level, Risk::Warning);
        assert_eq!(bluetooth("Disabled").risk_level, Risk::Warning);
        assert_eq!(bluetooth("Manual").risk_level, Risk::Ok);
    }
}
