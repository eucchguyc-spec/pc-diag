//! One controller and one real-time consumer per logger. No ETL files,
//! target process handles, system-wide kernel logger takeover, or privilege changes.
use super::{Kind, Timeline};
use std::mem::{offset_of, size_of};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_CANCELLED, ERROR_CTX_CLOSE_PENDING, ERROR_MORE_DATA, ERROR_SUCCESS,
    ERROR_WMI_INSTANCE_NOT_FOUND, GetLastError, HANDLE, WIN32_ERROR,
};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Diagnostics::Etw::*;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{GUID, Owned, PCWSTR, PWSTR};

#[path = "events.rs"]
mod events;

pub(super) fn elevated() -> Result<bool, String> {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo-handle is the caller's own process, the out-handle
    // is writable and the only requested access is TOKEN_QUERY.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .map_err(|err| format!("OpenProcessToken:HRESULT:0x{:08X}", err.code().0))?;
    // SAFETY: OpenProcessToken returned a uniquely owned handle. Owned
    // calls CloseHandle on every return path, including failed queries.
    let token = unsafe { Owned::new(token) };
    let mut info = TOKEN_ELEVATION::default();
    let size = size_of::<TOKEN_ELEVATION>() as u32;
    let mut written = 0;
    // SAFETY: token is live, info has the exact size and alignment required
    // by TokenElevation and written is a separate valid output parameter.
    unsafe {
        GetTokenInformation(
            *token,
            TokenElevation,
            Some(std::ptr::from_mut(&mut info).cast()),
            size,
            &mut written,
        )
    }
    .map_err(|err| format!("TokenElevation:HRESULT:0x{:08X}", err.code().0))?;
    if written != size {
        return Err("TokenElevation:InvalidLength".into());
    }
    Ok(info.TokenIsElevated != 0)
}

pub(super) fn clock() -> Option<i64> {
    let mut count = 0;
    // SAFETY: count is a writable LARGE_INTEGER for this synchronous call.
    unsafe { QueryPerformanceCounter(&mut count) }.ok()?;
    Some(count)
}

pub(super) fn frequency() -> Option<i64> {
    let mut hz = 0;
    // SAFETY: hz is a writable LARGE_INTEGER for this synchronous call.
    unsafe { QueryPerformanceFrequency(&mut hz) }.ok()?;
    (hz > 0).then_some(hz)
}

static PRESENT_IN_USE: AtomicBool = AtomicBool::new(false);
static DPC_IN_USE: AtomicBool = AtomicBool::new(false);

impl Kind {
    fn occupied(self) -> &'static AtomicBool {
        match self {
            Self::Present => &PRESENT_IN_USE,
            Self::Dpc => &DPC_IN_USE,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Present => "present",
            Self::Dpc => "dpc",
        }
    }

    fn source(self) -> &'static str {
        match self {
            Self::Present => "Present",
            Self::Dpc => "DPC",
        }
    }

    fn session_id(self) -> GUID {
        // Only our own process's reserved name + matching session GUID can
        // be reclaimed. A second live recorder never replaces the first.
        let namespace = match self {
            Self::Present => 0xf1a7bebc_5518_453f_ac06_26e100000000u128,
            Self::Dpc => 0x7bc46b0e_3f66_4834_8305_6af400000000u128,
        };
        GUID::from_u128(namespace | u128::from(std::process::id()))
    }
}

#[repr(C)]
struct Properties {
    props: EVENT_TRACE_PROPERTIES,
    logger: [u16; 1025],
    file: [u16; 1025],
}

impl Properties {
    fn new() -> Self {
        Self {
            props: EVENT_TRACE_PROPERTIES {
                Wnode: WNODE_HEADER {
                    BufferSize: size_of::<Self>() as u32,
                    Flags: WNODE_FLAG_TRACED_GUID,
                    ClientContext: 1, // QPC, paired with RAW_TIMESTAMP at OpenTrace.
                    ..Default::default()
                },
                LoggerNameOffset: offset_of!(Self, logger) as u32,
                LogFileNameOffset: offset_of!(Self, file) as u32,
                ..Default::default()
            },
            logger: [0; 1025],
            file: [0; 1025],
        }
    }

    fn for_start(kind: Kind) -> Self {
        let mut p = Self::new();
        p.props.Wnode.Guid = kind.session_id();
        p.props.LogFileNameOffset = 0;
        p.props.BufferSize = 64;
        p.props.FlushTimer = 1;
        p.props.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
        if matches!(kind, Kind::Dpc) {
            p.props.LogFileMode |= EVENT_TRACE_SYSTEM_LOGGER_MODE;
            p.props.EnableFlags =
                EVENT_TRACE_FLAG_DPC | EVENT_TRACE_FLAG_INTERRUPT | EVENT_TRACE_FLAG_IMAGE_LOAD;
        }
        p
    }

    fn ptr(&mut self) -> *mut EVENT_TRACE_PROPERTIES {
        std::ptr::from_mut(self).cast()
    }
}

fn reclaim(kind: Kind, name: PCWSTR) -> Result<(), String> {
    let mut query = Properties::new();
    // SAFETY: name points to our NUL-terminated logger name. Properties
    // contains both trailing buffers required by ControlTraceW.
    let status = unsafe {
        ControlTraceW(
            CONTROLTRACE_HANDLE::default(),
            name,
            query.ptr(),
            EVENT_TRACE_CONTROL_QUERY,
        )
    };
    if status == ERROR_WMI_INSTANCE_NOT_FOUND {
        return Ok(());
    }
    if status != ERROR_SUCCESS {
        return Err(error("Query", status));
    }
    if query.props.Wnode.Guid != kind.session_id() {
        return Err("NameConflict".into());
    }
    // Stop by this handle, never by a name that may have been recycled.
    let handle = CONTROLTRACE_HANDLE {
        // SAFETY: QUERY supplies the existing session's historical context.
        Value: unsafe { query.props.Wnode.Anonymous1.HistoricalContext },
    };
    if handle.Value == 0 {
        return Err("UnverifiedStaleHandle".into());
    }
    let mut props = Properties::new();
    props.props.Wnode.Guid = kind.session_id();
    // SAFETY: Only the verified stale controller is addressed. All output
    // fields are backed by the writable Properties allocation.
    let status = unsafe {
        ControlTraceW(
            handle,
            PCWSTR::null(),
            props.ptr(),
            EVENT_TRACE_CONTROL_STOP,
        )
    };
    match status {
        ERROR_SUCCESS | ERROR_WMI_INSTANCE_NOT_FOUND | ERROR_MORE_DATA => Ok(()),
        _ => Err(error("StaleStop", status)),
    }
}

fn error(operation: &str, status: WIN32_ERROR) -> String {
    let access = if status == ERROR_ACCESS_DENIED {
        ":AccessDenied"
    } else {
        ""
    };
    format!("{operation}:Win32:{}{access}", status.0)
}

// EVENT_FILTER_EVENT_ID with exactly N event IDs in its trailing array.
#[repr(C)]
struct IdFilter<const N: usize> {
    include: u8,
    reserved: u8,
    count: u16,
    ids: [u16; N],
}

fn enable<const N: usize>(
    handle: CONTROLTRACE_HANDLE,
    provider: GUID,
    keyword: u64,
    ids: [u16; N],
) -> WIN32_ERROR {
    let filter = IdFilter {
        include: 1,
        reserved: 0,
        count: N as u16,
        ids,
    };
    let mut descriptor = EVENT_FILTER_DESCRIPTOR {
        Ptr: std::ptr::from_ref(&filter) as u64,
        Size: size_of_val(&filter) as u32,
        Type: EVENT_FILTER_TYPE_EVENT_ID,
    };
    let parameters = ENABLE_TRACE_PARAMETERS {
        Version: ENABLE_TRACE_PARAMETERS_VERSION_2,
        EnableFilterDesc: &mut descriptor,
        FilterDescCount: 1,
        ..Default::default()
    };
    // SAFETY: The controller is live and all filter structures, arrays and
    // GUIDs remain valid for the entire synchronous enable request.
    unsafe {
        EnableTraceEx2(
            handle,
            &provider,
            EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
            TRACE_LEVEL_VERBOSE as u8,
            keyword,
            0,
            1000,
            Some(&parameters),
        )
    }
}

// Keep test controllers entirely separate from Windows handles. Tests can
// exercise the real Drop and join paths without opening a kernel logger.
#[cfg(test)]
type TestControl = Box<dyn FnMut(&mut Properties, EVENT_TRACE_CONTROL) -> WIN32_ERROR>;
enum Controller {
    Windows(CONTROLTRACE_HANDLE),
    #[cfg(test)]
    Simulated(TestControl),
}

impl Controller {
    fn stop(&mut self, output: &mut Properties) -> WIN32_ERROR {
        let operation = EVENT_TRACE_CONTROL_STOP;
        match self {
            Self::Windows(handle) => {
                // SAFETY: this handle was acquired by StartTraceW, properties
                // and its trailing string buffers are writable through STOP.
                unsafe { ControlTraceW(*handle, PCWSTR::null(), output.ptr(), operation) }
            }
            #[cfg(test)]
            Self::Simulated(control) => control(output, operation),
        }
    }
}

pub(super) struct Trace {
    kind: Kind,
    name: Vec<u16>,
    timeline: Arc<Mutex<Timeline>>,
    controller: Option<Controller>,
    consumer: Option<PROCESSTRACE_HANDLE>,
    worker: Option<JoinHandle<WIN32_ERROR>>,
}

impl Trace {
    pub(super) fn start(
        kind: Kind,
        timeline: Arc<Mutex<Timeline>>,
        reasons: &mut Vec<String>,
    ) -> Option<Self> {
        let label = kind.label();
        let name = format!("pc-diag-{label}-{}\0", std::process::id())
            .encode_utf16()
            .collect();
        if kind.occupied().swap(true, Ordering::AcqRel) {
            reasons.push(format!("ETW:{}:AlreadyRecording", kind.source()));
            return None;
        }
        let mut trace = Self {
            kind,
            name,
            timeline,
            controller: None,
            consumer: None,
            worker: None,
        };
        if let Err(err) = trace.open(reasons) {
            let fallback = match kind {
                Kind::Present => "",
                Kind::Dpc => ":PDH",
            };
            reasons.push(format!("ETW:{}:{err}{fallback}", kind.source()));
            trace.finish(reasons);
            return None;
        }
        Some(trace)
    }

    fn open(&mut self, reasons: &mut Vec<String>) -> Result<(), String> {
        let name = PCWSTR(self.name.as_ptr());
        reclaim(self.kind, name)?;
        let mut properties = Properties::for_start(self.kind);
        let mut handle = CONTROLTRACE_HANDLE::default();
        // SAFETY: Properties is contiguous with a writable logger name
        // buffer. The name and out-handle live through this call.
        let status = unsafe { StartTraceW(&mut handle, name, properties.ptr()) };
        if status != ERROR_SUCCESS {
            return Err(error("StartTraceW", status));
        }
        self.controller = Some(Controller::Windows(handle)); // Every subsequent failure goes through Drop.
        let mut file = EVENT_TRACE_LOGFILEW {
            LoggerName: PWSTR(self.name.as_mut_ptr()),
            Anonymous1: EVENT_TRACE_LOGFILEW_0 {
                ProcessTraceMode: PROCESS_TRACE_MODE_REAL_TIME
                    | PROCESS_TRACE_MODE_EVENT_RECORD
                    | PROCESS_TRACE_MODE_RAW_TIMESTAMP,
            },
            Anonymous2: EVENT_TRACE_LOGFILEW_1 {
                EventRecordCallback: Some(events::callback),
            },
            Context: Arc::as_ptr(&self.timeline).cast_mut().cast(),
            ..Default::default()
        };
        // SAFETY: OpenTrace copies the configuration. The allocation owning
        // LoggerName and the Arc backing Context survive until after join.
        let consumer = unsafe { OpenTraceW(&mut file) };
        if consumer.Value == usize::MAX as u64 {
            // SAFETY: no intervening OS calls since OpenTraceW.
            return Err(error("OpenTraceW", unsafe { GetLastError() }));
        }
        self.consumer = Some(consumer);
        self.worker = Some(
            thread::Builder::new()
                .name(format!("etw-{}", self.kind.label()))
                .spawn(move || {
                    // SAFETY: consumer comes from OpenTraceW and has only one
                    // ProcessTrace caller. Drop stops the session and joins us.
                    unsafe { ProcessTrace(&[consumer], None, None) }
                })
                .map_err(|e| {
                    format!(
                        "ConsumerThread:Win32:{}",
                        e.raw_os_error().unwrap_or_default()
                    )
                })?,
        );
        if matches!(self.kind, Kind::Present) {
            let dxgi = enable(handle, events::DXGI, 0x2, [42, 55]);
            let kernel = enable(handle, events::DXGKRNL, 0x0800_0000, [184]);
            if dxgi != ERROR_SUCCESS && kernel != ERROR_SUCCESS {
                return Err(format!(
                    "{}:{}",
                    error("DXGI", dxgi),
                    error("DxgKrnl", kernel)
                ));
            }
            for (name, result) in [("DXGI", dxgi), ("DxgKrnl", kernel)] {
                if result != ERROR_SUCCESS {
                    reasons.push(format!("ETW:Present:{}", error(name, result)));
                }
            }
        }
        Ok(())
    }

    fn finish_inner(&mut self, reasons: &mut Vec<String>) {
        let source = self.kind.source();
        if let Some(controller) = &mut self.controller {
            let mut output = Properties::new();
            output.props.Wnode.Guid = self.kind.session_id();
            let status = controller.stop(&mut output);
            match status {
                ERROR_SUCCESS | ERROR_WMI_INSTANCE_NOT_FOUND | ERROR_MORE_DATA => {
                    self.controller = None;
                    if output.props.EventsLost != 0 || output.props.RealTimeBuffersLost != 0 {
                        reasons.push(format!(
                            "ETW:{source}:EventsLost:{}:BuffersLost:{}",
                            output.props.EventsLost, output.props.RealTimeBuffersLost
                        ));
                    }
                }
                _ => {
                    reasons.push(format!("ETW:{source}:{}", error("Stop", status)));
                    // Unblock the consumer even if the controller failed.
                    // Keep the controller for a final retry in Drop.
                    self.close(reasons);
                }
            }
        }
        if let Some(worker) = self.worker.take() {
            match worker.join() {
                Ok(ERROR_SUCCESS | ERROR_CANCELLED) => (),
                Ok(status) => {
                    reasons.push(format!("ETW:{source}:{}", error("ProcessTrace", status)))
                }
                Err(_) => reasons.push(format!("ETW:{source}:ConsumerTerminated")),
            }
        }
        self.close(reasons);
    }

    fn close(&mut self, reasons: &mut Vec<String>) {
        if let Some(consumer) = self.consumer.take() {
            // SAFETY: this is the sole CloseTrace for the OpenTraceW handle.
            // Windows permits closing a running real-time consumer.
            let status = unsafe { CloseTrace(consumer) };
            if !matches!(status, ERROR_SUCCESS | ERROR_CTX_CLOSE_PENDING) {
                reasons.push(format!(
                    "ETW:{}:{}",
                    self.kind.source(),
                    error("CloseTrace", status)
                ));
            }
        }
    }

    pub(super) fn finish(mut self, reasons: &mut Vec<String>) {
        self.finish_inner(reasons);
    }
}

impl Drop for Trace {
    fn drop(&mut self) {
        let mut ignored = Vec::new();
        self.finish_inner(&mut ignored);
        if self.controller.is_some() {
            // An unwind can reach Drop without an explicit finish().
            self.finish_inner(&mut ignored);
        }
        self.kind.occupied().store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod cleanup {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn logger(calls: &Arc<AtomicUsize>, fail_once: bool) -> Trace {
        let calls = calls.clone();
        let stop = Controller::Simulated(Box::new(move |out, op| {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            assert_eq!(op, EVENT_TRACE_CONTROL_STOP);
            assert_eq!(out.props.Wnode.Guid, Kind::Present.session_id());
            if fail_once && n == 0 {
                ERROR_ACCESS_DENIED
            } else {
                ERROR_SUCCESS
            }
        }));
        Trace {
            kind: Kind::Present,
            name: vec![0],
            timeline: Arc::default(),
            controller: Some(stop),
            consumer: None,
            worker: None,
        }
    }

    #[test]
    fn early_return_and_normal_finish_stop_exactly_once() {
        let calls = Arc::new(AtomicUsize::new(0));
        drop(logger(&calls, false)); // StartTrace succeeded, OpenTrace failed.
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let mut errors = vec![];
        logger(&calls, false).finish(&mut errors);
        assert!(errors.is_empty());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn worker_panic_is_joined_after_stop_and_context_is_released() {
        let calls = Arc::new(AtomicUsize::new(0));
        let mut trace = logger(&calls, false);
        let timeline = Arc::downgrade(&trace.timeline);
        trace.worker = Some(thread::spawn(|| panic!("synthetic consumer error")));
        let mut reasons = vec![];
        trace.finish(&mut reasons);
        assert!(reasons.iter().any(|s| s.ends_with("ConsumerTerminated")));
        assert!(timeline.upgrade().is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn caller_unwind_and_stop_error_keep_ownership_until_retry() {
        let calls = Arc::new(AtomicUsize::new(0));
        let result = std::panic::catch_unwind(|| {
            let _trace = logger(&calls, true);
            panic!("synthetic cancellation during sampling");
        });
        assert!(result.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        let calls = Arc::new(AtomicUsize::new(0));
        let mut errors = vec![];
        logger(&calls, true).finish(&mut errors);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(errors.iter().any(|e| e.contains("AccessDenied")));
    }
}
