//! Bounded, passive radio and connected-endpoint queries. A disconnected
//! network link does not imply that its PnP controller has disappeared.
use crossbeam_channel::bounded;
use diag_model::{
    BluetoothPeripheral, WirelessAdapterInfo as Adapter, WirelessDiagnosticsReport as Report,
};
use std::time::{Duration, Instant};
use windows::{
    Devices::{
        Bluetooth::{BluetoothConnectionStatus, BluetoothDevice, BluetoothLEDevice},
        Enumeration::{DeviceInformation, DeviceInformationCollection},
        Radios::{Radio, RadioKind, RadioState},
    },
    Win32::{
        Foundation::HANDLE,
        NetworkManagement::WiFi::*,
        System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    },
    core::{GUID, HSTRING},
};

pub(crate) struct Wlan(HANDLE);

impl Drop for Wlan {
    fn drop(&mut self) {
        // SAFETY: this wrapper uniquely owns a successful WlanOpenHandle result.
        let _ = unsafe { WlanCloseHandle(self.0, None) };
    }
}

pub(crate) struct QueryData(*mut std::ffi::c_void);
impl QueryData {
    pub(crate) fn as_ptr(&self) -> *mut std::ffi::c_void {
        self.0
    }
}
impl Drop for QueryData {
    fn drop(&mut self) {
        // SAFETY: one release for the non-null WlanQueryInterface allocation.
        unsafe { WlanFreeMemory(self.0) };
    }
}

impl Wlan {
    pub(crate) fn open() -> Option<Self> {
        let mut handle = HANDLE::default();
        let mut version = 0;
        // SAFETY: outputs are valid and distinct; reserved must be null.
        let err = unsafe { WlanOpenHandle(WLAN_API_VERSION_2_0, None, &mut version, &mut handle) };
        if err == 0 { Some(Self(handle)) } else { None }
    }

    pub(crate) fn query(
        &self,
        guid: &GUID,
        opcode: WLAN_INTF_OPCODE,
    ) -> Option<(QueryData, usize)> {
        let mut len = 0;
        let mut data = std::ptr::null_mut();
        // SAFETY: active client, borrowed interface ID, two writable SDK outputs.
        let rc =
            unsafe { WlanQueryInterface(self.0, guid, opcode, None, &mut len, &mut data, None) };
        if rc != 0 || data.is_null() {
            return None;
        }
        Some((QueryData(data), len as usize))
    }

    fn link(&self, guid: &GUID) -> Option<&'static str> {
        let (data, len) = self.query(guid, wlan_intf_opcode_interface_state)?;
        if len < size_of::<WLAN_INTERFACE_STATE>() {
            return None;
        }
        // SAFETY: this opcode returns a WLAN_INTERFACE_STATE (transparent i32);
        // the complete field is inside the live allocation. No SSID is requested.
        let state = unsafe { data.0.cast::<WLAN_INTERFACE_STATE>().read_unaligned() };
        #[allow(non_upper_case_globals)]
        Some(match state {
            wlan_interface_state_connected => "Connected",
            wlan_interface_state_disconnected => "Disconnected",
            wlan_interface_state_associating => "Associating",
            wlan_interface_state_authenticating => "Authenticating",
            wlan_interface_state_disconnecting => "Disconnecting",
            wlan_interface_state_discovering => "Discovering",
            wlan_interface_state_not_ready => "NotReady",
            wlan_interface_state_ad_hoc_network_formed => "AdHoc",
            _ => return None,
        })
    }
    fn radio(&self, guid: &GUID) -> Option<&'static str> {
        let (data, len) = self.query(guid, wlan_intf_opcode_radio_state)?;
        let start = std::mem::offset_of!(WLAN_RADIO_STATE, PhyRadioState);
        if len < start {
            return None;
        }
        // SAFETY: this opcode returns WLAN_RADIO_STATE; only read the fixed u32
        // prefix here. Some providers return just the populated part of the array.
        let count = unsafe { data.0.cast::<u32>().read_unaligned() } as usize;
        if !(1..=64).contains(&count) || count > (len - start) / size_of::<WLAN_PHY_RADIO_STATE>() {
            return None;
        }
        let mut enabled = false;
        let mut unknown = false;
        for i in 0..count {
            // SAFETY: count is bounded by both the byte count and the SDK limit;
            // the PHY struct contains only integers and transparent newtypes.
            let phy = unsafe {
                data.0
                    .byte_add(start)
                    .cast::<WLAN_PHY_RADIO_STATE>()
                    .add(i)
                    .read_unaligned()
            };
            let hw = phy.dot11HardwareRadioState;
            let sw = phy.dot11SoftwareRadioState;
            if hw == dot11_radio_state_on && sw == dot11_radio_state_on {
                enabled = true;
            } else if hw != dot11_radio_state_off && sw != dot11_radio_state_off {
                unknown = true;
            }
        }
        if enabled {
            Some("On")
        } else if unknown {
            None
        } else {
            Some("Off")
        }
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: created only after successful RoInitialize, dropped on that thread.
        unsafe { RoUninitialize() };
    }
}

fn endpoints(
    collection: DeviceInformationCollection,
) -> windows::core::Result<Vec<BluetoothPeripheral>> {
    let mut out = Vec::new();
    for i in 0..collection.Size()? {
        let d = collection.GetAt(i)?;
        out.push(BluetoothPeripheral {
            instance_id: d.Id()?.to_string_lossy(),
            name: d.Name()?.to_string_lossy(),
            connected: true,
        });
    }
    Ok(out)
}

/// All WinRT operations share the same deadline; a late callback owns only
/// its result sender, never the live report or a borrowed worker pointer.
fn connected(selector: HSTRING, deadline: Instant) -> Option<Vec<BluetoothPeripheral>> {
    let op = DeviceInformation::FindAllAsyncAqsFilter(&selector).ok()?;
    let (send, recv) = bounded(1);
    op.when(move |result| {
        let _ = send.try_send(result.and_then(endpoints).ok());
    })
    .ok()?;
    if let Ok(rows) = recv.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        rows
    } else {
        let _ = op.Cancel();
        None
    }
}

fn radio_states(deadline: Instant) -> Vec<(RadioKind, String, RadioState)> {
    let Ok(op) = Radio::GetRadiosAsync() else {
        return vec![];
    };
    let (send, recv) = bounded(1);
    let registered = op.when(move |result| {
        let mut out = vec![];
        if let Ok(radios) = result {
            for i in 0..radios.Size().unwrap_or_default() {
                if let Ok(radio) = radios.GetAt(i)
                    && let (Ok(kind), Ok(name), Ok(state)) =
                        (radio.Kind(), radio.Name(), radio.State())
                {
                    out.push((kind, name.to_string_lossy(), state));
                }
            }
        }
        let _ = send.try_send(out);
    });
    if registered.is_ok()
        && let Ok(rows) = recv.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        return rows;
    }
    let _ = op.Cancel();
    vec![]
}

fn map_radios(
    adapters: &mut [Adapter],
    radios: &[(RadioKind, String, RadioState)],
    kind: RadioKind,
) {
    let present = adapters.iter().filter(|a| a.is_present).count();
    let radio_count = radios.iter().filter(|r| r.0 == kind).count();
    for a in adapters
        .iter_mut()
        .filter(|a| a.is_present && a.radio_state == "Unknown")
    {
        let mut matches = radios.iter().filter(|(k, n, _)| {
            *k == kind && (n.eq_ignore_ascii_case(&a.name) || present == 1 && radio_count == 1)
        });
        if let Some((_, _, state)) = matches.next()
            && matches.next().is_none()
        {
            a.radio_state = match *state {
                RadioState::On => "On",
                RadioState::Off => "Off",
                RadioState::Disabled => "Disabled",
                _ => "Unknown",
            }
            .to_owned();
        }
    }
}

fn wlan(report: &mut Report) {
    if !report.wifi_adapters.iter().any(Adapter::online) {
        return;
    }
    let client = Wlan::open();
    for a in report.wifi_adapters.iter_mut().filter(|a| a.online()) {
        if let Some(client) = client.as_ref()
            && let Some(id) = a.interface_guid.as_deref()
            && let Ok(guid) = GUID::try_from(id.trim_matches(['{', '}']))
        {
            if let Some(state) = client.link(&guid) {
                a.link_state = state.into();
            }
            if let Some(radio) = client.radio(&guid) {
                a.radio_state = radio.into();
            }
        }
        if a.link_state == "Unknown" {
            report
                .warnings
                .push(format!("{} · 無法讀取 WLAN 介面連線狀態。", a.name));
        }
    }
}

pub(super) fn enrich(report: &mut Report, full: bool) {
    wlan(report);
    let bt = report.bluetooth_adapters.iter().any(Adapter::online);
    if !bt
        && !report
            .wifi_adapters
            .iter()
            .any(|a| a.online() && a.radio_state == "Unknown")
    {
        return;
    }
    // windows-rs retains agile WinRT factories in process-wide caches. If the
    // last scan tears down the MTA, the next GetRadiosAsync can reuse a stale
    // factory. Keep one MTA usage reference across scans and watcher restarts.
    static MTA: std::sync::OnceLock<Result<(), i32>> = std::sync::OnceLock::new();
    if let Err(code) = MTA.get_or_init(|| windows::core::init_mta().map_err(|e| e.code().0)) {
        report
            .warnings
            .push(format!("WinRT · init_mta 0x{code:08X}"));
        return;
    }
    // SAFETY: called on the collection thread. If another apartment has already
    // been selected, leave its initialization count and state unchanged.
    if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
        report
            .warnings
            .push("無法讀取 WinRT 無線電與藍牙周邊狀態。".into());
        return;
    }
    let _apartment = Apartment;
    let deadline = Instant::now() + Duration::from_millis(if full { 1500 } else { 350 });
    let radios = radio_states(deadline);
    map_radios(&mut report.wifi_adapters, &radios, RadioKind::WiFi);
    map_radios(
        &mut report.bluetooth_adapters,
        &radios,
        RadioKind::Bluetooth,
    );
    if report
        .wifi_adapters
        .iter()
        .chain(&report.bluetooth_adapters)
        .any(|a| a.online() && a.radio_state == "Unknown")
    {
        report
            .warnings
            .push("部分無線電開關狀態無法讀取，已保留 Unknown。".into());
    }
    if !bt {
        return;
    }
    let mut complete = true;
    // Both selectors restrict enumeration to existing connections. Do not
    // discover nearby devices, issue pairing requests or open a GATT session.
    for selector in [
        BluetoothDevice::GetDeviceSelectorFromConnectionStatus(
            BluetoothConnectionStatus::Connected,
        ),
        BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(
            BluetoothConnectionStatus::Connected,
        ),
    ] {
        if let Ok(filter) = selector
            && Instant::now() < deadline
            && let Some(rows) = connected(filter, deadline)
        {
            report.peripherals.extend(rows);
        } else {
            complete = false;
        }
    }
    report
        .peripherals
        .sort_by(|a, b| a.instance_id.cmp(&b.instance_id));
    report
        .peripherals
        .dedup_by(|a, b| a.instance_id == b.instance_id);
    report.peripherals_available = complete;
    if !complete {
        report
            .warnings
            .push("藍牙周邊連線盤點未完整，暫不判定周邊斷線。".into());
    } else if report
        .bluetooth_adapters
        .iter()
        .filter(|a| a.online())
        .count()
        == 1
        && let Some(a) = report.bluetooth_adapters.iter_mut().find(|a| a.online())
    {
        a.link_state = if report.peripherals.is_empty() {
            "NoConnectedPeripheral"
        } else {
            "Connected"
        }
        .into();
    }
}

#[cfg(test)]
#[test]
fn do_not_assign_a_radio_to_the_wrong_device_or_to_a_ghost() {
    let mut rows = [
        Adapter {
            name: "A".into(),
            is_present: true,
            radio_state: "Unknown".into(),
            ..Default::default()
        },
        Adapter {
            name: "B".into(),
            is_present: true,
            radio_state: "Unknown".into(),
            ..Default::default()
        },
        Adapter {
            name: "A".into(),
            is_present: false,
            radio_state: "Unknown".into(),
            ..Default::default()
        },
    ];
    map_radios(
        &mut rows,
        &[(RadioKind::Bluetooth, "B".into(), RadioState::Off)],
        RadioKind::Bluetooth,
    );
    assert_eq!(rows[0].radio_state, "Unknown");
    assert_eq!(rows[1].radio_state, "Off");
    assert_eq!(rows[2].radio_state, "Unknown");
}
