//! No polling: CfgMgr32 wakes a blocked receiver. The native callback never
//! borrows the object that performs the actual enumeration or touches the UI.
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded};
use std::{
    ffi::c_void,
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_NOTIFY_ACTION, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER,
    CM_NOTIFY_FILTER_FLAG_ALL_INTERFACE_CLASSES, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
    CM_Register_Notification, CM_Unregister_Notification, CR_SUCCESS, HCMNOTIFICATION,
};

const QUIET: Duration = Duration::from_millis(300);
const MAX_BURST: Duration = Duration::from_secs(1);

struct DeviceNotifyState {
    changes: Arc<AtomicU64>,
    wake: Sender<()>,
}

unsafe extern "system" fn changed(
    _notification: HCMNOTIFICATION,
    context: *const c_void,
    _action: CM_NOTIFY_ACTION,
    _data: *const CM_NOTIFY_EVENT_DATA,
    _size: u32,
) -> u32 {
    // SAFETY: the owned raw Arc is registered before the first callback and
    // not reclaimed until CM_Unregister_Notification has waited for the last.
    if let Some(state) = unsafe { context.cast::<DeviceNotifyState>().as_ref() } {
        state.changes.fetch_add(1, Ordering::Release);
        // Bounded capacity one. An outstanding token already wakes the worker.
        let _ = state.wake.try_send(());
    }
    0
}

struct Registration {
    handle: HCMNOTIFICATION,
    context: *const DeviceNotifyState,
}

// SAFETY: CfgMgr32 allows deregistration on a different non-callback thread.
// Ownership is unique. The context is an immutable, thread-safe Arc allocation.
unsafe impl Send for Registration {}

impl Registration {
    fn new(state: Arc<DeviceNotifyState>) -> io::Result<Self> {
        let filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            Flags: CM_NOTIFY_FILTER_FLAG_ALL_INTERFACE_CLASSES,
            ..Default::default()
        };
        let context = Arc::into_raw(state);
        let mut handle = HCMNOTIFICATION::default();
        // SAFETY: valid fixed-size SDK filter, callback ABI and handle output.
        // The raw strong reference exists even if the callback fires immediately.
        let status = unsafe {
            CM_Register_Notification(&filter, Some(context.cast()), Some(changed), &mut handle)
        };
        if status != CR_SUCCESS {
            // SAFETY: no registration exists on failure. Consume the single
            // strong reference transferred above, exactly once.
            drop(unsafe { Arc::from_raw(context) });
            return Err(io::Error::other(format!(
                "CM_Register_Notification:0x{:X}",
                status.0
            )));
        }
        Ok(Self { handle, context })
    }

    fn release(self) -> io::Result<()> {
        // SAFETY: this owner is consumed exactly once, never from the CM callback.
        let status = unsafe { CM_Unregister_Notification(self.handle) };
        if status != CR_SUCCESS {
            // Keep the raw strong reference if the OS cannot confirm quiescence.
            // A late callback can only see a disconnected sender, not freed memory.
            return Err(io::Error::other(format!(
                "CM_Unregister_Notification:0x{:X}",
                status.0
            )));
        }
        // SAFETY: Windows has completed all native callbacks. This is the
        // unique matching from_raw for the successful registration.
        drop(unsafe { Arc::from_raw(self.context) });
        Ok(())
    }
}

fn debounce(rx: Receiver<()>, changes: Arc<AtomicU64>, stop: Arc<AtomicBool>, emit: impl Fn()) {
    let mut delivered = 0;
    while rx.recv().is_ok() {
        if stop.load(Ordering::Acquire) {
            return;
        }
        let mut observed = changes.load(Ordering::Acquire);
        if observed == delivered {
            continue;
        }
        let start = Instant::now();
        let mut last = start;
        loop {
            if stop.load(Ordering::Acquire) {
                return;
            }
            let remaining = MAX_BURST
                .saturating_sub(start.elapsed())
                .min(QUIET.saturating_sub(last.elapsed()));
            if remaining.is_zero() {
                break;
            }
            match rx.recv_timeout(remaining) {
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => break,
                Ok(()) => {
                    let now = changes.load(Ordering::Acquire);
                    if now != observed {
                        observed = now;
                        last = Instant::now();
                    }
                }
            }
        }
        if stop.load(Ordering::Acquire) {
            return;
        }
        delivered = observed;
        emit();
    }
}

/// One registration and one sleeping debounce worker. Callers should enqueue
/// a refresh request in the closure and leave device I/O on a separate worker.
pub struct DeviceChangeWatcher {
    registration: Option<Registration>,
    wake: Sender<()>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl DeviceChangeWatcher {
    pub fn start<F: Fn() + Send + 'static>(on_debounced_change: F) -> io::Result<Self> {
        Self::create(on_debounced_change, Registration::new)
    }
    fn create<F: Fn() + Send + 'static>(
        emit: F,
        register: impl FnOnce(Arc<DeviceNotifyState>) -> io::Result<Registration>,
    ) -> io::Result<Self> {
        let (tx, rx) = bounded(1);
        let changes = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let halted = stop.clone();
        let count = changes.clone();
        let handle = thread::Builder::new()
            .name("pc-diag-pnp-debounce".into())
            .spawn(move || debounce(rx, count, halted, emit))?;
        let mut watcher = Self {
            registration: None,
            wake: tx.clone(),
            stop,
            thread: Some(handle),
        };
        // If registration fails, the provisional owner still stops and joins.
        watcher.registration = Some(register(Arc::new(DeviceNotifyState { changes, wake: tx }))?);
        Ok(watcher)
    }
    fn shutdown(&mut self) -> io::Result<()> {
        let status = self
            .registration
            .take()
            .map(Registration::release)
            .transpose();
        self.stop.store(true, Ordering::Release);
        let _ = self.wake.try_send(());
        if let Some(worker) = self.thread.take()
            && worker.thread().id() != thread::current().id()
            && worker.join().is_err()
        {
            return Err(io::Error::other("DeviceChangeWatcher:WorkerPanic"));
        }
        status.map(|_| ())
    }
    pub fn close(mut self) -> io::Result<()> {
        self.shutdown()
    }
}
impl Drop for DeviceChangeWatcher {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

#[cfg(test)]
mod tests;
