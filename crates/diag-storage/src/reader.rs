//! Single outstanding, read-only physical I/O. Neither bytes nor handles escape.
mod allocation;
pub(crate) use allocation::AllocationMap;

use crate::scan::ReadStatus;
use std::{
    io,
    mem::ManuallyDrop,
    pin::Pin,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};
use windows::Win32::{
    Foundation::{
        CloseHandle, ERROR_CRC, ERROR_DEVICE_HARDWARE_ERROR, ERROR_DISK_CORRUPT,
        ERROR_DISK_OPERATION_FAILED, ERROR_GEN_FAILURE, ERROR_IO_DEVICE, ERROR_IO_INCOMPLETE,
        ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, ERROR_READ_FAULT, ERROR_SECTOR_NOT_FOUND,
        ERROR_SEM_TIMEOUT, ERROR_TIMEOUT, GENERIC_READ, HANDLE, WAIT_EVENT, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_NO_BUFFERING, FILE_FLAG_OVERLAPPED, FILE_FLAG_SEQUENTIAL_SCAN,
        FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile,
    },
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED, OVERLAPPED_0, OVERLAPPED_0_0},
        Threading::{CreateEventW, ResetEvent, WaitForSingleObject},
    },
};
use windows::core::{Error, HSTRING};

const CANCEL_TIMEOUT_MS: u32 = 3000;
const STOP_POLL_MS: u32 = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pending {
    Completed,
    TimedOut,
    Cancelled,
    WaitFailed,
}

// A device timeout may be much longer than a reasonable stop latency.
// Check the same cancellation flag between waits without restarting the
// timeout budget on each wakeup.
fn wait_pending(
    timeout_ms: u32,
    cancelled: &AtomicBool,
    mut wait: impl FnMut(u32) -> WAIT_EVENT,
) -> Pending {
    let start = Instant::now();
    let mut remaining = timeout_ms;
    loop {
        if cancelled.load(Ordering::Acquire) {
            return Pending::Cancelled;
        }
        if remaining == 0 {
            return Pending::TimedOut;
        }
        let slice = remaining.min(STOP_POLL_MS);
        match wait(slice) {
            WAIT_OBJECT_0 => return Pending::Completed,
            WAIT_TIMEOUT => {
                let elapsed = u32::try_from(start.elapsed().as_millis()).unwrap_or(u32::MAX);
                remaining = (remaining - slice).min(timeout_ms.saturating_sub(elapsed));
            }
            _ => return Pending::WaitFailed,
        }
    }
}

fn win_error(error: Error) -> io::Error {
    let code = error.code().0 as u32;
    if code >> 16 == 0x8007 {
        io::Error::from_raw_os_error((code & 0xffff) as i32)
    } else {
        io::Error::other(format!("HRESULT_{code:08X}"))
    }
}

struct Handle(HANDLE);

impl Handle {
    fn read_only(path: &str, flags: FILE_FLAGS_AND_ATTRIBUTES) -> io::Result<Self> {
        let name = HSTRING::from(path);
        // SAFETY: live UTF-16 string, no optional pointers or template handle.
        // FILE_SHARE_WRITE only allows other handles to continue writing.
        unsafe {
            CreateFileW(
                &name,
                GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                flags,
                None,
            )
        }
        .map(Self)
        .map_err(win_error)
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: owned return of a successful CreateFileW or CreateEventW.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

// Allocate initialized backing storage once. The aligned interior never grows
// or moves, even if the Vec metadata is transferred to the retirement list.
struct Operation {
    event: Handle,
    overlapped: Pin<Box<OVERLAPPED>>,
    storage: Vec<u8>,
    start: usize,
}

impl Operation {
    fn new(sector: usize) -> io::Result<Self> {
        // SAFETY: private manual reset event, no name or security attributes.
        let event = Handle(unsafe { CreateEventW(None, true, false, None) }.map_err(win_error)?);
        let alignment = sector.max(4096);
        let mut storage = vec![0; crate::scan::MIB + alignment - 1];
        let start = storage.as_mut_ptr().align_offset(alignment);
        if start >= alignment {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        Ok(Self {
            event,
            storage,
            start,
            overlapped: Box::pin(OVERLAPPED::default()),
        })
    }

    fn completed(&self) -> bool {
        // SAFETY: this is our event, kept alive for the entire pending request.
        unsafe { WaitForSingleObject(self.event.0, 0) == WAIT_OBJECT_0 }
    }
}

pub(crate) struct PhysicalDriveReader {
    index: u32,
    sector: u32,
    timeout_ms: u32,
    disk: Option<Handle>,
    pub(crate) unbuffered: bool,
    rebind_allowed: bool,
    // A new or reopened handle receives a request only after identity validation.
    idle: Option<Operation>,
    retired: Vec<ManuallyDrop<Operation>>,
}

fn open(index: u32, unbuffered: bool) -> io::Result<Handle> {
    let mut flags = FILE_FLAG_OVERLAPPED | FILE_FLAG_SEQUENTIAL_SCAN;
    if unbuffered {
        flags |= FILE_FLAG_NO_BUFFERING;
    }
    Handle::read_only(&format!(r"\\.\PhysicalDrive{index}"), flags)
}

impl PhysicalDriveReader {
    pub(crate) fn new(
        index: u32,
        sector: u32,
        rebind_allowed: bool,
        timeout_ms: u32,
    ) -> io::Result<Self> {
        if !sector.is_power_of_two() || !(512..=65536).contains(&sector) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let (disk, unbuffered) = match open(index, true) {
            Ok(disk) => (disk, true),
            Err(_) => (open(index, false)?, false),
        };
        Ok(Self {
            index,
            sector,
            disk: Some(disk),
            unbuffered,
            rebind_allowed,
            idle: None,
            timeout_ms,
            retired: Vec::new(),
        })
    }

    fn reap(&mut self) {
        for i in (0..self.retired.len()).rev() {
            if self.retired[i].completed() {
                drop(ManuallyDrop::into_inner(self.retired.swap_remove(i)));
            }
        }
    }

    /// Check the index after each open, including the first. Device numbers
    /// can be reused between initial inventory and opening the raw handle.
    pub(crate) fn prepare(&mut self, serial: &str, capacity: u64) -> io::Result<()> {
        self.prepare_with(serial, capacity, open, crate::native::inspect)
    }

    fn prepare_with(
        &mut self,
        serial: &str,
        capacity: u64,
        reopen: impl FnOnce(u32, bool) -> io::Result<Handle>,
        inspect: impl FnOnce(u32) -> io::Result<diag_model::DriveStorageReport>,
    ) -> io::Result<()> {
        if self.idle.is_some() {
            return Ok(());
        }
        let replacement = if self.disk.is_none() {
            self.reap();
            if self.retired.len() >= 2 {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "CancellationPending",
                ));
            }
            if !self.rebind_allowed || serial.trim().is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "DriveRebindBlocked",
                ));
            }
            Some(reopen(self.index, self.unbuffered)?)
        } else {
            None
        };
        let drive = inspect(self.index)?;
        if drive.device_index != self.index
            || drive.capacity_bytes != capacity
            || drive.sector_size != self.sector
            || drive.serial != serial
        {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "DriveChanged"));
        }
        self.idle = Some(Operation::new(self.sector as usize)?);
        if let Some(disk) = replacement {
            self.disk = Some(disk);
        }
        Ok(())
    }

    pub(crate) fn read(
        &mut self,
        offset: u64,
        len: usize,
        cancelled: &AtomicBool,
    ) -> io::Result<ReadStatus> {
        if cancelled.load(Ordering::Acquire) {
            return Ok(ReadStatus::Cancelled);
        }
        if !offset.is_multiple_of(u64::from(self.sector))
            || !len.is_multiple_of(self.sector as usize)
            || !(1..=crate::scan::MIB).contains(&len)
        {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let disk = self.disk.as_ref().ok_or(io::ErrorKind::NotConnected)?.0;
        let mut op = self.idle.take().ok_or(io::ErrorKind::NotConnected)?;
        let event = op.event.0;
        // SAFETY: only an idle request can have its event reset.
        unsafe { ResetEvent(event) }.map_err(win_error)?;
        *op.overlapped = OVERLAPPED {
            hEvent: event,
            Anonymous: OVERLAPPED_0 {
                Anonymous: OVERLAPPED_0_0 {
                    Offset: offset as u32,
                    OffsetHigh: (offset >> 32) as u32,
                },
            },
            ..Default::default()
        };

        // Cancellation alone never proves completion. From submission until
        // confirmed completion, even unwinding must not free the allocations.
        let mut pending = ManuallyDrop::new(op);
        let ptr: *mut OVERLAPPED = pending.overlapped.as_mut().get_mut();
        let start = pending.start;
        let buf = &mut pending.storage[start..start + len];
        // SAFETY: len <= 1 MiB, aligned initialized allocation, unique heap
        // OVERLAPPED and event. The OS retains both addresses, so use only
        // raw handles and the same raw pointer until the request completes.
        let submitted = unsafe { ReadFile(disk, Some(buf), None, Some(ptr)) };
        let mut outcome = Pending::Completed;
        match submitted {
            Err(error) if error.code() == ERROR_IO_PENDING.to_hresult() => {
                outcome = wait_pending(self.timeout_ms, cancelled, |ms| {
                    // SAFETY: the private event remains owned through retirement.
                    unsafe { WaitForSingleObject(event, ms) }
                });
                if outcome != Pending::Completed {
                    // SAFETY: cancel only this request. ERROR_NOT_FOUND is
                    // possible if the read completed concurrently.
                    let _ = unsafe { CancelIoEx(disk, Some(ptr)) };
                    // SAFETY: same still-live private event.
                    if unsafe { WaitForSingleObject(event, CANCEL_TIMEOUT_MS) } != WAIT_OBJECT_0 {
                        self.retire(pending);
                        return match outcome {
                            Pending::Cancelled => Ok(ReadStatus::Cancelled),
                            Pending::TimedOut => Ok(ReadStatus::TimedOut),
                            _ => Err(io::Error::other("WaitFailed")),
                        };
                    }
                }
            }
            Err(error) => {
                self.idle = Some(ManuallyDrop::into_inner(pending));
                return failed_read(error);
            }
            Ok(()) => {}
        }

        let mut bytes = 0;
        // SAFETY: ReadFile completed immediately or its private event signaled.
        // Output count is a call-scoped DWORD and no buffer is borrowed here.
        let result = unsafe { GetOverlappedResult(disk, ptr, &mut bytes, false) };
        if result
            .as_ref()
            .is_err_and(|e| e.code() == ERROR_IO_INCOMPLETE.to_hresult())
        {
            // The event contradicted the request status. Do not use that
            // same event as evidence of completion later. Leave the guarded
            // storage allocated and stop without reading from it.
            self.disk = None;
            return Err(io::Error::other("InconsistentCompletion"));
        }
        self.idle = Some(ManuallyDrop::into_inner(pending));
        match outcome {
            Pending::Cancelled => Ok(ReadStatus::Cancelled),
            Pending::WaitFailed => Err(io::Error::other("WaitFailed")),
            _ => classify_completion(result, outcome == Pending::TimedOut, bytes, len),
        }
    }

    fn retire(&mut self, pending: ManuallyDrop<Operation>) {
        self.retired.push(pending);
        self.disk = None; // close, invalidate, force a fresh file + request next time
    }
}

impl Drop for PhysicalDriveReader {
    fn drop(&mut self) {
        // If even close failed to complete a request, keep that request's
        // allocations and event alive until process exit. At most two such
        // requests per scan. Closing the file is not a completion barrier.
        self.reap();
    }
}

fn classify_completion(
    result: windows::core::Result<()>,
    timed_out: bool,
    bytes: u32,
    len: usize,
) -> io::Result<ReadStatus> {
    // A cancellation may race successful completion or another terminal
    // error. In particular, unplugging a drive is not a failed sector.
    match result {
        Err(e) if timed_out && e.code() == ERROR_OPERATION_ABORTED.to_hresult() => {
            Ok(ReadStatus::TimedOut)
        }
        Err(e) => failed_read(e),
        Ok(()) if timed_out => Ok(ReadStatus::TimedOut),
        Ok(()) if bytes as usize == len => Ok(ReadStatus::Ok),
        Ok(()) => Ok(ReadStatus::Failed),
    }
}

fn failed_read(error: Error) -> io::Result<ReadStatus> {
    // Only medium/device read errors are candidates for re-verification.
    // Resource, permission and unsupported-stack errors stop the scan.
    if [ERROR_TIMEOUT, ERROR_SEM_TIMEOUT]
        .iter()
        .any(|e| error.code() == e.to_hresult())
    {
        return Ok(ReadStatus::TimedOut);
    }
    if [
        ERROR_CRC,
        ERROR_DEVICE_HARDWARE_ERROR,
        ERROR_DISK_CORRUPT,
        ERROR_DISK_OPERATION_FAILED,
        ERROR_GEN_FAILURE,
        ERROR_IO_DEVICE,
        ERROR_READ_FAULT,
        ERROR_SECTOR_NOT_FOUND,
    ]
    .iter()
    .any(|e| error.code() == e.to_hresult())
    {
        Ok(ReadStatus::Failed)
    } else {
        Err(win_error(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{
        Foundation::{
            ERROR_ACCESS_DENIED, ERROR_DEVICE_NOT_CONNECTED, ERROR_INVALID_USER_BUFFER,
            ERROR_NOT_ENOUGH_MEMORY,
        },
        System::Threading::SetEvent,
    };

    #[test]
    fn stop_during_a_pending_read_does_not_wait_for_the_device_timeout() {
        let cancelled = AtomicBool::new(false);
        let result = wait_pending(u32::MAX - 1, &cancelled, |ms| {
            assert_eq!(ms, STOP_POLL_MS);
            cancelled.store(true, Ordering::Release);
            WAIT_TIMEOUT
        });
        assert_eq!(result, Pending::Cancelled);
        assert_eq!(
            wait_pending(3000, &cancelled, |_| panic!("stop was already requested")),
            Pending::Cancelled
        );
        // No file handle or operation is needed when stopped before submission.
        let mut reader = test_reader(false);
        reader.disk = None;
        assert_eq!(
            reader.read(0, 512, &cancelled).unwrap(),
            ReadStatus::Cancelled
        );
    }

    #[test]
    fn pending_read_distinguishes_completion_timeout_and_wait_failure() {
        let cancelled = AtomicBool::new(false);
        let mut budget = STOP_POLL_MS * 2 + 1;
        let result = wait_pending(budget, &cancelled, |ms| {
            assert!((1..=STOP_POLL_MS).contains(&ms));
            budget = budget.checked_sub(ms).expect("timeout budget was reset");
            WAIT_TIMEOUT
        });
        assert_eq!(result, Pending::TimedOut);
        assert_eq!(
            wait_pending(1000, &cancelled, |_| WAIT_OBJECT_0),
            Pending::Completed
        );
        assert_eq!(
            wait_pending(1000, &cancelled, |_| {
                windows::Win32::Foundation::WAIT_FAILED
            }),
            Pending::WaitFailed
        );
    }

    #[test]
    fn unbuffered_overlapped_read_uses_real_windows_io_on_an_ordinary_file() -> io::Result<()> {
        // Exercise the production submission and completion path without a physical disk.
        let path =
            std::env::current_exe()?.with_file_name(format!("io-{}.fixture", std::process::id()));
        let file = std::fs::File::create_new(&path)?;
        file.set_len((crate::scan::MIB + 65536) as u64)?;
        drop(file);
        let flags = FILE_FLAG_NO_BUFFERING | FILE_FLAG_OVERLAPPED | FILE_FLAG_SEQUENTIAL_SCAN;
        let disk = Handle::read_only(path.to_str().unwrap(), flags)?;
        let mut reader = PhysicalDriveReader {
            index: u32::MAX,
            sector: 4096,
            disk: Some(disk),
            unbuffered: true,
            rebind_allowed: false,
            idle: Some(Operation::new(4096)?),
            timeout_ms: 3000,
            retired: Vec::new(),
        };
        let cancelled = AtomicBool::new(false);
        let first = reader.read(0, crate::scan::MIB, &cancelled);
        let second = reader.read(crate::scan::MIB as u64, 65536, &cancelled);
        let invalid = reader.read(1, 4096, &cancelled);
        drop(reader);
        std::fs::remove_file(path)?;
        assert_eq!(first?, ReadStatus::Ok);
        assert_eq!(second?, ReadStatus::Ok);
        assert_eq!(invalid.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        Ok(())
    }

    #[test]
    fn interrupted_or_unsupported_io_is_not_surface_damage() {
        for code in [
            ERROR_ACCESS_DENIED,
            ERROR_DEVICE_NOT_CONNECTED,
            ERROR_INVALID_USER_BUFFER,
            ERROR_NOT_ENOUGH_MEMORY,
        ] {
            assert_eq!(
                failed_read(code.into()).unwrap_err().raw_os_error(),
                Some(code.0 as i32)
            );
        }
        assert_eq!(
            failed_read(ERROR_TIMEOUT.into()).unwrap(),
            ReadStatus::TimedOut
        );
        assert_eq!(failed_read(ERROR_CRC.into()).unwrap(), ReadStatus::Failed);
    }

    #[test]
    fn late_completion_distinguishes_cancellation_from_device_removal() {
        for code in [
            ERROR_DEVICE_NOT_CONNECTED,
            ERROR_ACCESS_DENIED,
            ERROR_NOT_ENOUGH_MEMORY,
        ] {
            let result = classify_completion(Err(code.into()), true, 0, 512);
            assert_eq!(result.unwrap_err().raw_os_error(), Some(code.0 as i32));
        }
        let aborted = || Err(ERROR_OPERATION_ABORTED.into());
        assert_eq!(
            classify_completion(aborted(), true, 0, 512).unwrap(),
            ReadStatus::TimedOut
        );
        assert_eq!(
            classify_completion(aborted(), false, 0, 512)
                .unwrap_err()
                .raw_os_error(),
            Some(ERROR_OPERATION_ABORTED.0 as i32)
        );
        assert_eq!(
            classify_completion(Ok(()), true, 512, 512).unwrap(),
            ReadStatus::TimedOut
        );
        assert_eq!(
            classify_completion(Err(ERROR_CRC.into()), true, 0, 512).unwrap(),
            ReadStatus::Failed
        );
    }

    fn test_reader(rebind_allowed: bool) -> PhysicalDriveReader {
        PhysicalDriveReader {
            index: 42,
            sector: 512,
            disk: Some(Operation::new(512).unwrap().event),
            unbuffered: true,
            rebind_allowed,
            idle: None,
            timeout_ms: 3000,
            retired: Vec::new(),
        }
    }

    fn test_identity(index: u32) -> io::Result<diag_model::DriveStorageReport> {
        Ok(diag_model::DriveStorageReport {
            device_index: index,
            serial: "A".into(),
            capacity_bytes: 1 << 30,
            sector_size: 512,
            ..Default::default()
        })
    }

    #[test]
    fn initial_identity_must_match_before_reading_and_is_only_queried_once() {
        let mut reader = test_reader(true);
        let no_open = |_, _| panic!("initial handle already open");
        for (serial, capacity, sector) in [
            ("B", 1 << 30, 512),
            ("A", 1 << 29, 512),
            ("A", 1 << 30, 4096),
        ] {
            let result = reader.prepare_with("A", 1 << 30, no_open, |index| {
                let mut drive = test_identity(index)?;
                drive.serial = serial.into();
                drive.capacity_bytes = capacity;
                drive.sector_size = sector;
                Ok(drive)
            });
            assert_eq!(result.unwrap_err().to_string(), "DriveChanged");
            assert!(reader.idle.is_none());
        }
        reader
            .prepare_with("A", 1 << 30, no_open, test_identity)
            .unwrap();
        assert!(reader.idle.is_some());
        reader
            .prepare_with("A", 1 << 30, no_open, |_| {
                panic!("duplicate identity query")
            })
            .unwrap();
    }

    #[test]
    fn ambiguous_or_missing_identity_disallows_reopen_before_any_io() {
        for (allowed, serial) in [(false, "A"), (false, ""), (true, "  ")] {
            let mut reader = test_reader(allowed);
            reader.disk = None;
            let result = reader.prepare_with(
                serial,
                1 << 30,
                |_, _| panic!("ambiguous reopen"),
                |_| panic!("ambiguous query"),
            );
            assert_eq!(result.unwrap_err().to_string(), "DriveRebindBlocked");
        }
    }

    #[test]
    fn a_reopened_handle_is_not_reused_after_a_mismatch() {
        let mut reader = test_reader(true);
        reader.disk = None;
        let reopen = |_, _| Ok(Operation::new(512)?.event);
        let changed = reader.prepare_with("B", 1 << 30, reopen, test_identity);
        assert_eq!(changed.unwrap_err().to_string(), "DriveChanged");
        assert!(reader.disk.is_none() && reader.idle.is_none());
        reader
            .prepare_with("A", 1 << 30, reopen, test_identity)
            .unwrap();
        assert!(reader.disk.is_some() && reader.idle.is_some());
    }

    #[test]
    fn retired_requests_are_reclaimed_only_after_signalling() {
        let mut reader = PhysicalDriveReader {
            index: u32::MAX,
            sector: 512,
            disk: None,
            unbuffered: true,
            rebind_allowed: true,
            idle: None,
            timeout_ms: 3000,
            retired: Vec::new(),
        };
        for _ in 0..2 {
            reader.retire(ManuallyDrop::new(Operation::new(512).unwrap()));
        }
        assert_eq!(
            reader.prepare("", 0).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert_eq!(reader.retired.len(), 2);
        for count in [1, 0] {
            // SAFETY: simulate kernel completion using only a live test event.
            unsafe { SetEvent(reader.retired[0].event.0) }.unwrap();
            reader.reap();
            assert_eq!(reader.retired.len(), count);
        }
    }

    #[test]
    fn all_supported_sector_sizes_have_room_for_full_aligned_reads() {
        for sector in [512, 4096, 8192, 65536] {
            let op = Operation::new(sector).unwrap();
            let buffer = &op.storage[op.start..op.start + crate::scan::MIB];
            assert!((buffer.as_ptr() as usize).is_multiple_of(sector.max(4096)));
            assert!(!op.completed());
        }
    }

    #[test]
    fn bad_geometry_is_rejected_before_opening_the_drive() {
        for sector in [0, 1, 511, 1000, 131072] {
            assert!(PhysicalDriveReader::new(u32::MAX, sector, false, 3000).is_err());
        }
    }
}
