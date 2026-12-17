//! Each worker owns its own file object and completion port. The caller
//! keeps the slot storage alive across the entire scoped thread group.
use super::Random;
use std::{
    alloc::{Layout, alloc_zeroed, dealloc},
    cell::UnsafeCell,
    fs::{File, OpenOptions},
    io,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::Path,
    pin::Pin,
    ptr::NonNull,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{
            ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_TIMEOUT, WIN32_ERROR,
        },
        Storage::FileSystem::{
            FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_NO_BUFFERING, FILE_FLAG_OVERLAPPED,
            FILE_FLAG_WRITE_THROUGH, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
            ReOpenFile, ReadFile, WriteFile,
        },
        System::IO::{
            CancelIoEx, CreateIoCompletionPort, GetQueuedCompletionStatus, OVERLAPPED,
            OVERLAPPED_0, OVERLAPPED_0_0,
        },
    },
    core::Owned,
};

const ALIGN: usize = 4096;
const POLL_MS: u32 = 25;

pub(super) enum Target {
    Raw(u32),
    File(Temporary),
}

// No constructor accepts an existing file or a device handle.
pub(super) struct Temporary(File);

impl Target {
    pub fn create(path: &Path) -> io::Result<Self> {
        // CREATE_NEW fails even for an existing reparse point. Only this
        // original handle marks the file for deletion; it outlives all passes.
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
            .custom_flags(
                (FILE_FLAG_DELETE_ON_CLOSE
                    | FILE_FLAG_OVERLAPPED
                    | FILE_FLAG_NO_BUFFERING
                    | FILE_FLAG_WRITE_THROUGH)
                    .0,
            )
            .open(path)?;
        Ok(Self::File(Temporary(file)))
    }

    fn worker(&self, writing: bool) -> io::Result<Operation> {
        let flags = FILE_FLAG_NO_BUFFERING | FILE_FLAG_OVERLAPPED;
        match self {
            Self::Raw(_) if writing => Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Bench:RawReadOnly",
            )),
            Self::Raw(index) => {
                let file = OpenOptions::new()
                    .read(true)
                    .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
                    .custom_flags(flags.0)
                    .open(format!(r"\\.\PhysicalDrive{index}"))?;
                Ok(Operation::Read(file))
            }
            Self::File(Temporary(owner)) => {
                // A duplicated handle would share the same completion port.
                // Reopen by handle to preserve identity across renames/remounts.
                // SAFETY: owner is live through all workers. ReOpenFile creates
                // a distinct file object with its own overlapped I/O state.
                let raw = unsafe {
                    ReOpenFile(
                        HANDLE(owner.as_raw_handle()),
                        if writing {
                            GENERIC_WRITE.0
                        } else {
                            GENERIC_READ.0
                        },
                        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                        flags | FILE_FLAG_WRITE_THROUGH,
                    )
                }?;
                // SAFETY: transfer the unique freshly returned file handle.
                let file = unsafe { File::from_raw_handle(raw.0) };
                Ok(if writing {
                    Operation::Write(Temporary(file))
                } else {
                    Operation::Read(file)
                })
            }
        }
    }
}

enum Operation {
    Read(File),
    Write(Temporary),
}
impl Operation {
    fn handle(&self) -> HANDLE {
        match self {
            Self::Read(file) | Self::Write(Temporary(file)) => HANDLE(file.as_raw_handle()),
        }
    }
}

struct AlignedBuffer {
    ptr: NonNull<u8>,
    layout: Layout,
}

impl AlignedBuffer {
    fn new(bytes: usize) -> io::Result<Self> {
        if bytes == 0 || !bytes.is_multiple_of(ALIGN) || bytes > u32::MAX as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Bench:Alignment",
            ));
        }
        let layout = Layout::from_size_align(bytes, ALIGN).map_err(io::Error::other)?;
        // SAFETY: layout is non-empty, checked, and valid. The returned
        // allocation is fully initialized and owned exclusively by this type.
        let ptr =
            NonNull::new(unsafe { alloc_zeroed(layout) }).ok_or(io::ErrorKind::OutOfMemory)?;
        Ok(Self { ptr, layout })
    }

    fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: self owns exactly this many initialized bytes. Only idle
        // slots lend out the slice. No borrow overlaps an in-flight transfer.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.layout.size()) }
    }
}

impl Drop for AlignedBuffer {
    fn drop(&mut self) {
        // SAFETY: exactly one owner, layout unchanged, all I/O already drained.
        unsafe { dealloc(self.ptr.as_ptr(), self.layout) };
    }
}

struct IoSlot {
    // The kernel writes this while the worker may inspect sibling slots.
    // Use UnsafeCell to match packet addresses without borrowing the data.
    operation: UnsafeCell<OVERLAPPED>,
    data: AlignedBuffer,
    block: usize,
    cursor: usize,
    start: Instant,
    pending: bool,
}

pub(super) struct Slots(Vec<Pin<Box<IoSlot>>>);

// SAFETY: Slots owns each allocation. It crosses thread boundaries only by
// exclusive scoped borrow and only while idle. OVERLAPPED stores offsets and
// a null hEvent, no thread-affine resources. Queue's exclusive borrow lasts
// through cancellation and draining, including on unwinding.
unsafe impl Send for Slots {}

impl Slots {
    #[cfg(test)]
    pub fn drained(&self) -> bool {
        !self.0.is_empty() && self.0.iter().all(|slot| !slot.pending)
    }

    pub fn new(depth: u32, bytes: u32, threads: u32, mut rng: Option<Random>) -> io::Result<Self> {
        // Rotate through at least 4 MiB of independent random data across
        // the slots, even at Q1. No generation or memcpy in timed writes.
        let block = bytes as usize;
        let count = if rng.is_some() {
            (4usize << 20).div_ceil(block * depth as usize * threads as usize)
        } else {
            1
        };
        let mut slots = Vec::with_capacity(depth as usize);
        for _ in 0..depth {
            let mut data = AlignedBuffer::new(block * count)?;
            if let Some(source) = &mut rng {
                source.fill(data.bytes());
            }
            slots.push(Box::pin(IoSlot {
                operation: UnsafeCell::new(OVERLAPPED::default()),
                data,
                block,
                cursor: 0,
                start: Instant::now(),
                pending: false,
            }));
        }
        Ok(Self(slots))
    }
}

pub(super) struct Queue<'a> {
    file: Operation,
    port: Owned<HANDLE>,
    // Own the pinned allocations while any request can remain outstanding.
    // Even forgetting the queue cannot return in-flight memory to the caller.
    slots: Vec<Pin<Box<IoSlot>>>,
    return_to: &'a mut Slots,
    outstanding: usize,
}

impl<'a> Queue<'a> {
    pub fn new(target: &Target, writing: bool, slots: &'a mut Slots) -> io::Result<Self> {
        let file = target.worker(writing)?;
        // SAFETY: newly opened overlapped file, no previous port or other users.
        let raw = unsafe { CreateIoCompletionPort(file.handle(), None, 0, 1) }?;
        // SAFETY: sole owner of this new port handle.
        let port = unsafe { Owned::new(raw) };
        Ok(Self {
            file,
            port,
            slots: std::mem::take(&mut slots.0),
            return_to: slots,
            outstanding: 0,
        })
    }

    pub fn pending(&self) -> usize {
        self.outstanding
    }

    pub fn submit(&mut self, index: usize, offset: u64) -> io::Result<()> {
        if self.slots[index].pending {
            return Err(io::Error::other("Bench:SlotBusy"));
        }
        // Split the idle slot once. Updating the pending bit after dispatch
        // must never form an exclusive reference to a kernel-owned OVERLAPPED.
        let IoSlot {
            operation,
            data,
            block,
            cursor,
            start,
            pending,
        } = self.slots[index].as_mut().get_mut();
        *operation.get_mut() = OVERLAPPED {
            Anonymous: OVERLAPPED_0 {
                Anonymous: OVERLAPPED_0_0 {
                    Offset: offset as u32,
                    OffsetHigh: (offset >> 32) as u32,
                },
            },
            ..Default::default()
        };
        let op = operation.get();
        let end = *cursor + *block;
        let size = data.layout.size();
        let transfer = &mut data.bytes()[*cursor..end];
        *cursor = if end == size { 0 } else { end };
        *start = Instant::now();
        // SAFETY: both pointers remain stable and exclusively assigned to
        // Windows until the port returns this slot. Neither synchronous
        // success nor ERROR_IO_PENDING allows early reuse. No skip-on-success
        // mode is enabled. Writes can only reach the private temporary file.
        let result = unsafe {
            match &self.file {
                Operation::Read(_) => ReadFile(self.file.handle(), Some(transfer), None, Some(op)),
                Operation::Write(Temporary(file)) => {
                    WriteFile(HANDLE(file.as_raw_handle()), Some(transfer), None, Some(op))
                }
            }
        };
        if let Err(e) = result
            && e.code() != ERROR_IO_PENDING.to_hresult()
        {
            return Err(e.into());
        }
        *pending = true;
        self.outstanding += 1;
        Ok(())
    }

    pub fn receive(&mut self) -> io::Result<Option<(usize, Duration)>> {
        let mut count = 0;
        let mut key = 0;
        let mut addr = std::ptr::null_mut();
        // SAFETY: all three outputs are writable. This worker is the only
        // consumer of the live port and only its own file can queue packets.
        let status = unsafe {
            GetQueuedCompletionStatus(*self.port, &mut count, &mut key, &mut addr, POLL_MS)
        };
        if addr.is_null() {
            return match status {
                Err(e) if e.code() == WIN32_ERROR(WAIT_TIMEOUT.0).to_hresult() => Ok(None),
                Err(e) => Err(e.into()),
                Ok(()) => Err(io::Error::other("Bench:EmptyPacket")),
            };
        }

        // Even FALSE plus a non-null OVERLAPPED dequeued one terminal packet.
        // Retire it before propagating errors so Drop never waits for it again.
        let now = Instant::now();
        let (i, slot) = self
            .slots
            .iter_mut()
            .enumerate()
            .find(|(_, s)| s.pending && s.operation.get() == addr)
            .ok_or_else(|| io::Error::other("Bench:UnknownPacket"))?;
        slot.pending = false;
        self.outstanding -= 1;
        status?;
        if count as usize != slot.block {
            return Err(io::Error::other(format!(
                "Bench:ShortIO {count}/{}",
                slot.block
            )));
        }
        Ok(Some((i, now.duration_since(slot.start))))
    }
}

impl Drop for Queue<'_> {
    fn drop(&mut self) {
        if self.outstanding != 0 {
            // SAFETY: this worker owns the file handle and all pending requests.
            // CancelIoEx is advisory. ERROR_NOT_FOUND may race completed requests
            // whose packets are already queued. Never release on timeout or error.
            let _ = unsafe { CancelIoEx(self.file.handle(), None) };
            while self.outstanding != 0 {
                let _ = self.receive();
            }
        }
        self.return_to.0 = std::mem::take(&mut self.slots);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffers_are_aligned_initialized_and_independent() {
        for bytes in [4096, 128 << 10, 1 << 20] {
            let mut buffer = AlignedBuffer::new(bytes).unwrap();
            assert!(buffer.ptr.as_ptr().addr().is_multiple_of(ALIGN));
            assert_eq!(buffer.bytes().len(), bytes);
            assert!(buffer.bytes().iter().all(|b| *b == 0));
        }
        assert!(AlignedBuffer::new(0).is_err());
        assert!(AlignedBuffer::new(4097).is_err());
    }

    #[test]
    fn raw_rejects_write_before_attempting_to_open_device() {
        assert!(
            matches!(Target::Raw(u32::MAX).worker(true), Err(e) if e.kind() == io::ErrorKind::PermissionDenied)
        );
    }
}
