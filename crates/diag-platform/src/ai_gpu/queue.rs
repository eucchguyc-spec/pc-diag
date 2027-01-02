use super::*;
use std::{ptr::NonNull, time::Duration};
use windows::{Win32::Foundation::HANDLE, core::Interface};

/// The containing struct owns all resources referenced by the list and
/// declares this queue first, so even an early return drains pending DMA.
pub(super) struct Queue {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    pending: u64,
}

impl Queue {
    pub(super) fn new(device: &ID3D12Device, kind: D3D12_COMMAND_LIST_TYPE) -> GpuResult<Self> {
        let desc = D3D12_COMMAND_QUEUE_DESC {
            Type: kind,
            ..Default::default()
        };
        // SAFETY: matching queue, allocator and command-list types are
        // created on a single live device. The fence starts signaled at 0.
        let queue = unsafe { device.CreateCommandQueue(&desc) }.map_err(dx)?;
        // SAFETY: valid device and no cross-adapter flags.
        let fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.map_err(dx)?;
        // SAFETY: the allocator is exclusive to this list.
        let allocator = unsafe { device.CreateCommandAllocator(kind) }.map_err(dx)?;
        // SAFETY: a new allocator is always ready to record a list.
        let list: ID3D12GraphicsCommandList =
            unsafe { device.CreateCommandList(0, kind, &allocator, None) }.map_err(dx)?;
        // SAFETY: a newly created command list is open.
        unsafe { list.Close() }.map_err(dx)?;
        Ok(Self {
            device: device.clone(),
            queue,
            fence,
            allocator,
            list,
            pending: 0,
        })
    }

    fn removed(&self) -> GpuResult<()> {
        // SAFETY: HRESULT query on the retained device.
        unsafe { self.device.GetDeviceRemovedReason() }.map_err(dx)
    }

    pub(super) fn wait(&self) -> GpuResult<()> {
        loop {
            // SAFETY: the fence is live, private and monotonic.
            let completed = unsafe { self.fence.GetCompletedValue() };
            if completed == u64::MAX {
                self.removed()?;
                return Err("D3D12 0x887A0005 DXGI_ERROR_DEVICE_REMOVED".into());
            }
            if completed >= self.pending {
                return Ok(());
            }
            // SAFETY: a null event requests a synchronous wait. Even if the
            // OS cannot allocate the event, never release an in-flight list.
            if unsafe {
                self.fence
                    .SetEventOnCompletion(self.pending, HANDLE::default())
            }
            .is_err()
            {
                self.removed()?;
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    pub(super) fn submit(
        &mut self,
        pipeline: Option<&ID3D12PipelineState>,
        record: impl FnOnce(&ID3D12GraphicsCommandList),
    ) -> GpuResult<()> {
        self.wait()?;
        // SAFETY: the preceding fence covers both the list and allocator.
        unsafe { self.allocator.Reset() }.map_err(dx)?;
        // SAFETY: only compute lists receive a matching compute pipeline.
        unsafe { self.list.Reset(&self.allocator, pipeline) }.map_err(dx)?;
        record(&self.list);
        // SAFETY: recording is complete and the list is still open.
        unsafe { self.list.Close() }.map_err(dx)?;
        let base: ID3D12CommandList = self.list.cast().map_err(dx)?;
        self.pending += 1;
        // SAFETY: only closed lists of this queue type are executed. The
        // owner keeps referenced resources alive until the fence completes.
        unsafe { self.queue.ExecuteCommandLists(&[Some(base)]) };
        loop {
            // SAFETY: pending is strictly increasing on a private queue.
            match unsafe { self.queue.Signal(&self.fence, self.pending) } {
                Ok(()) => return Ok(()),
                Err(_) => {
                    self.removed()?;
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }

    pub(super) fn copy(
        &mut self,
        dst: &ID3D12Resource,
        src: &ID3D12Resource,
        offset: u64,
        bytes: u64,
    ) -> GpuResult<()> {
        self.submit(None, |list| {
            // SAFETY: callers use equal-sized buffers or a common prefix
            // and hold them on this device until the queue is drained.
            unsafe { list.CopyBufferRegion(dst, offset, src, offset, bytes) };
        })
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        let _ = self.wait();
    }
}

/// A persistently mapped upload or readback resource. Only ranges whose
/// previous GPU accesses have been fenced may be touched by the CPU.
pub(super) struct Staging {
    pub resource: ID3D12Resource,
    start: NonNull<u8>,
    bytes: usize,
    upload: bool,
}

impl Staging {
    pub(super) fn new(device: &ID3D12Device, bytes: usize, upload: bool) -> GpuResult<Self> {
        let heap = if upload {
            D3D12_HEAP_TYPE_UPLOAD
        } else {
            D3D12_HEAP_TYPE_READBACK
        };
        let resource = buffer(device, bytes as u64, heap, false)?;
        let read = D3D12_RANGE {
            Begin: 0,
            End: if upload { 0 } else { bytes },
        };
        let mut ptr = std::ptr::null_mut();
        // SAFETY: only CPU-visible, single-subresource heaps are mapped.
        unsafe { resource.Map(0, Some(&read), Some(&mut ptr)) }.map_err(dx)?;
        let start = NonNull::new(ptr.cast()).ok_or("D3D12 mapped null staging buffer")?;
        Ok(Self {
            resource,
            start,
            bytes,
            upload,
        })
    }

    pub(super) fn write(&mut self, offset: usize, data: &[u8]) {
        assert!(self.upload && offset <= self.bytes && data.len() <= self.bytes - offset);
        // SAFETY: data is independent host memory and the target fits the
        // writable mapped range. No previous upload is pending.
        unsafe {
            std::ptr::copy_nonoverlapping(
                data.as_ptr(),
                self.start.as_ptr().add(offset),
                data.len(),
            );
        }
    }

    pub(super) fn read(&self, data: &mut [u8]) {
        assert!(!self.upload && data.len() <= self.bytes);
        // SAFETY: a completed readback initializes the requested prefix and
        // the destination is independent host memory.
        unsafe {
            std::ptr::copy_nonoverlapping(self.start.as_ptr(), data.as_mut_ptr(), data.len());
        }
    }

    pub(super) fn relay(&self, dest: &mut Self, offset: usize, len: usize) {
        let limit = self.bytes.min(dest.bytes);
        assert!(!self.upload && dest.upload && offset <= limit && len <= limit - offset);
        // SAFETY: two separate mapped resources. Source DMA is complete,
        // and the concurrent DMA operations use disjoint byte ranges.
        unsafe {
            std::ptr::copy_nonoverlapping(
                self.start.as_ptr().add(offset),
                dest.start.as_ptr().add(offset),
                len,
            );
        }
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let written = D3D12_RANGE {
            Begin: 0,
            End: if self.upload { self.bytes } else { 0 },
        };
        // SAFETY: one successful map per instance. Its queue drops first.
        unsafe { self.resource.Unmap(0, Some(&written)) };
    }
}
