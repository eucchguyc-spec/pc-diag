//! Thread-affine CM and WLAN registrations. Windows may invoke callbacks during
//! registration and waits for in-flight callbacks when unregistering.
use chrono::{DateTime, Utc};
use crossbeam_channel::{Receiver, Sender, bounded};
use std::{
    collections::HashMap,
    ffi::c_void,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::SystemTime,
};
use windows::Win32::{
    Devices::{
        Bluetooth::GUID_BTHPORT_DEVICE_INTERFACE, DeviceAndDriverInstallation::*,
        Usb::GUID_DEVINTERFACE_USB_DEVICE,
    },
    Foundation::{ERROR_SUCCESS, HANDLE},
    NetworkManagement::{
        IpHelper::ConvertInterfaceLuidToGuid,
        Ndis::{GUID_DEVINTERFACE_NET, NET_LUID_LH},
        WiFi::*,
    },
};

/// Link state can change without a devnode arrival. Reuse this worker's
/// existing CM registration and poll only the retained Ethernet LUIDs.
pub fn poll_lan(adapters: &mut [diag_model::LanAdapterInfo]) {
    super::lan::refresh(adapters);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Pnp,
    PnpRemoval,
    InterfaceRemoved(u128),
    InterfaceArrived,
    WifiDisconnected(u128),
    WifiConnected(u128),
    Radio(u128, &'static str),
}

#[derive(Clone, Copy, Debug)]
pub struct Notice {
    pub at: DateTime<Utc>,
    pub change: Change,
}

// Use an opaque non-reused cookie instead of dereferencing callback context.
// A late callback, even after an OS teardown failure, cannot reach freed state.
static NEXT: AtomicUsize = AtomicUsize::new(1);
struct Sink {
    tx: Sender<Notice>,
    radio: Option<u128>,
}

impl Sink {
    fn accepts(&self, change: Change) -> bool {
        match (self.radio, change) {
            (Some(wanted), Change::Radio(id, _)) => wanted == id,
            (None, Change::Radio(..)) => false,
            (filter, _) => filter.is_none(),
        }
    }
}
static SINKS: LazyLock<Mutex<HashMap<usize, Sink>>> = LazyLock::new(Mutex::default);

fn notify(cookie: usize, change: Change) {
    let sink = SINKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&cookie)
        .filter(|sink| sink.accepts(change))
        .map(|sink| sink.tx.clone());
    if let Some(tx) = sink {
        let _ = tx.try_send(Notice {
            at: SystemTime::now().into(),
            change,
        });
    }
}

unsafe extern "system" fn pnp(
    _: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    _: *const CM_NOTIFY_EVENT_DATA,
    _: u32,
) -> u32 {
    let change = if action == CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL {
        Change::PnpRemoval
    } else {
        Change::Pnp
    };
    let _ = std::panic::catch_unwind(|| notify(context.addr(), change));
    0
}

unsafe extern "system" fn wlan(data: *mut L2_NOTIFICATION_DATA, context: *mut c_void) {
    let _ = std::panic::catch_unwind(|| {
        // SAFETY: WLAN supplies a callback-scoped notification. No borrowed
        // pointer or network payload leaves this function.
        let Some(n) = (unsafe { data.as_ref() }) else {
            return;
        };
        let guid = n.InterfaceGuid.to_u128();
        if n.NotificationSource == WLAN_NOTIFICATION_SOURCE_MSM {
            let code = WLAN_NOTIFICATION_MSM(n.NotificationCode as i32);
            if code == wlan_notification_msm_roaming_start {
                notify(context.addr(), Change::Radio(guid, "WLAN · 漫遊開始"));
            } else if code == wlan_notification_msm_roaming_end {
                notify(context.addr(), Change::Radio(guid, "WLAN · 漫遊結束"));
            }
            return;
        }
        if n.NotificationSource != WLAN_NOTIFICATION_SOURCE_ACM {
            return;
        }
        let code = WLAN_NOTIFICATION_ACM(n.NotificationCode as i32);
        let change = if code == wlan_notification_acm_scan_complete {
            Change::Radio(guid, "WLAN · 掃描完成")
        } else if code == wlan_notification_acm_scan_fail {
            Change::Radio(guid, "WLAN · 掃描失敗")
        } else if code == wlan_notification_acm_disconnected {
            Change::WifiDisconnected(guid)
        } else if code == wlan_notification_acm_connection_complete {
            Change::WifiConnected(guid)
        } else if code == wlan_notification_acm_interface_arrival {
            Change::InterfaceArrived
        } else if code == wlan_notification_acm_interface_removal {
            Change::InterfaceRemoved(guid)
        } else {
            return;
        };
        notify(context.addr(), change);
    });
}

/// Construct and drop on the worker, never from a callback.
pub struct Registration {
    cookie: usize,
    cm: Vec<HCMNOTIFICATION>,
    wlan: Option<HANDLE>,
    pub warnings: Vec<String>,
}

impl Registration {
    pub fn start(tx: Sender<Notice>) -> std::io::Result<Self> {
        Self::open(tx, None)
    }
    fn open(tx: Sender<Notice>, radio: Option<u128>) -> std::io::Result<Self> {
        let cookie = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| std::io::Error::other("Wireless:RegistrationLimit"))?;
        let mut guard = Self {
            cookie,
            cm: Vec::with_capacity(3),
            wlan: None,
            warnings: Vec::new(),
        };
        SINKS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(cookie, Sink { tx, radio });
        let ctx = Some(std::ptr::without_provenance(cookie));
        for (label, class) in [
            ("Net", GUID_DEVINTERFACE_NET),
            ("Bluetooth", GUID_BTHPORT_DEVICE_INTERFACE),
            ("USB", GUID_DEVINTERFACE_USB_DEVICE),
        ]
        .into_iter()
        .filter(|_| radio.is_none())
        {
            let filter = CM_NOTIFY_FILTER {
                cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
                FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
                u: CM_NOTIFY_FILTER_0 {
                    DeviceInterface: CM_NOTIFY_FILTER_0_0 { ClassGuid: class },
                },
                ..Default::default()
            };
            let mut handle = HCMNOTIFICATION::default();
            // SAFETY: fixed-size filter and output live throughout the call.
            // The cookie is an integer token that neither side dereferences.
            let rc = unsafe { CM_Register_Notification(&filter, ctx, Some(pnp), &mut handle) };
            if rc == CR_SUCCESS {
                guard.cm.push(handle)
            } else {
                guard
                    .warnings
                    .push(format!("CM_Register_Notification/{label}:0x{:X}", rc.0));
            }
        }
        let mut client = HANDLE::default();
        let mut version = 0;
        // SAFETY: both outputs are live and reserved is NULL.
        let rc = unsafe { WlanOpenHandle(2, None, &mut version, &mut client) };
        if rc == 0 {
            guard.wlan = Some(client);
            let subscribe = |sources| {
                // SAFETY: the client belongs to the guard and the callback has the SDK ABI.
                unsafe {
                    WlanRegisterNotification(client, sources, false, Some(wlan), ctx, None, None)
                }
            };
            let mut rc = if radio.is_some() {
                subscribe(WLAN_NOTIFICATION_SOURCE_ACM | WLAN_NOTIFICATION_SOURCE_MSM)
            } else {
                subscribe(WLAN_NOTIFICATION_SOURCE_ACM)
            };
            // MSM can require additional WLAN permissions. Keep the passive
            // ACM notifications when the OS denies the combined subscription.
            if rc != 0 && radio.is_some() {
                rc = subscribe(WLAN_NOTIFICATION_SOURCE_ACM);
            }
            if rc != 0 {
                guard
                    .warnings
                    .push(format!("WlanRegisterNotification:{rc}"))
            }
        } else {
            guard.warnings.push(format!("WlanOpenHandle:{rc}"))
        }
        Ok(guard)
    }
}

/// Passive scan / roaming observations for the selected interface only.
/// This never calls WlanScan or retrieves a network name or BSSID.
pub struct PingRadio {
    _registration: Registration,
    rx: Receiver<Notice>,
}

impl PingRadio {
    pub fn start(luid: u64) -> Option<Self> {
        if luid == 0 {
            return None;
        }
        let id = NET_LUID_LH { Value: luid };
        let mut guid = windows::core::GUID::zeroed();
        // SAFETY: the local input and writable GUID outlive this synchronous call.
        if unsafe { ConvertInterfaceLuidToGuid(&id, &mut guid) } != ERROR_SUCCESS {
            return None;
        }
        let (tx, rx) = bounded(128);
        let guard = Registration::open(tx, Some(guid.to_u128())).ok()?;
        if guard.wlan.is_none() || !guard.warnings.is_empty() {
            return None;
        }
        Some(Self {
            _registration: guard,
            rx,
        })
    }
    pub fn drain(&self) -> Vec<(DateTime<Utc>, String)> {
        self.rx
            .try_iter()
            .filter_map(|n| match n.change {
                Change::Radio(_, message) => Some((n.at, message.into())),
                _ => None,
            })
            .collect()
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        // Release this lock before any API that waits for callbacks.
        SINKS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.cookie);
        for handle in self.cm.drain(..) {
            // SAFETY: one call per successful registration outside the callback.
            let _ = unsafe { CM_Unregister_Notification(handle) };
        }
        if let Some(client) = self.wlan.take() {
            // SAFETY: the guard still owns the handle, unregister with a null callback.
            let _ = unsafe {
                WlanRegisterNotification(
                    client,
                    WLAN_NOTIFICATION_SOURCE_NONE,
                    false,
                    None,
                    None,
                    None,
                    None,
                )
            };
            // SAFETY: no other owner can close the client.
            let _ = unsafe { WlanCloseHandle(client, None) };
        }
    }
}

#[cfg(test)]
#[test]
fn rapid_register_and_drop_disconnects_callbacks_even_without_wlan_service() {
    for _ in 0..3 {
        let (tx, rx) = crossbeam_channel::bounded(4);
        let guard = Registration::start(tx).unwrap();
        let cookie = guard.cookie;
        assert!(SINKS.lock().unwrap().contains_key(&cookie));
        drop(guard);
        assert!(!SINKS.lock().unwrap().contains_key(&cookie));
        notify(cookie, Change::Pnp);
        rx.try_iter().for_each(drop);
        assert!(matches!(
            rx.try_recv(),
            Err(crossbeam_channel::TryRecvError::Disconnected)
        ));
    }
}

#[test]
fn radio_capture_filters_other_interfaces_and_unregisters() {
    for _ in 0..3 {
        let (tx, rx) = bounded(8);
        let registration = Registration::open(tx, Some(42)).unwrap();
        let key = registration.cookie;
        notify(key, Change::Radio(43, "wrong interface"));
        notify(key, Change::WifiConnected(42));
        notify(key, Change::Radio(42, "scan"));
        let observer = PingRadio {
            _registration: registration,
            rx,
        };
        let records = observer.drain();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].1, "scan");
        drop(observer);
        assert!(!SINKS.lock().unwrap().contains_key(&key));
    }
}
