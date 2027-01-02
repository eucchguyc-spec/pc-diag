use super::{
    queue::{Queue, Staging},
    *,
};

/// Copy-only commands on a hardware queue. Staging resources are resident
/// D3D12 upload/readback heaps, not pageable Vec storage submitted as DMA.
pub struct Transfer {
    queue: Queue,
    device_memory: ID3D12Resource,
    upload: Staging,
    readback: Staging,
    bytes: u64,
    luid: String,
}

impl Transfer {
    pub fn new(luid: &str, mib: u32) -> GpuResult<Self> {
        if !(1..=256).contains(&mib) {
            return Err(format!("{luid}: expected a 1–256 MiB transfer"));
        }
        let bytes = u64::from(mib) * MIB;
        let adapter = Adapter::open(luid)?;
        if available_ram()? < 2 * bytes
            || adapter.headroom()? < if adapter.uma { 3 * bytes } else { bytes }
        {
            return Err(format!(
                "{luid}: insufficient DXGI budget or staging RAM for {mib} MiB"
            ));
        }
        let device = &adapter.device;
        let mut upload = Staging::new(device, bytes as usize, true)?;
        let readback = Staging::new(device, bytes as usize, false)?;
        let device_memory = buffer(device, bytes, D3D12_HEAP_TYPE_DEFAULT, false)?;
        // CPU first-touch is outside all timings. Avoid zero-page shortcuts.
        let mut seed = 0x72f1_30a5_u32;
        let mut tile = vec![0; MIB as usize];
        for word in tile.as_chunks_mut::<4>().0 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            *word = seed.to_le_bytes();
        }
        for offset in (0..bytes as usize).step_by(tile.len()) {
            upload.write(offset, &tile);
        }
        let queue = Queue::new(device, D3D12_COMMAND_LIST_TYPE_COPY)?;
        Ok(Self {
            queue,
            device_memory,
            upload,
            readback,
            bytes,
            luid: luid.into(),
        })
    }

    fn wait(&self) -> GpuResult<()> {
        self.queue
            .wait()
            .map_err(|error| format!("{}: {error}", self.luid))
    }

    fn submit(&mut self, upload: bool, offset: u64, bytes: u64) -> GpuResult<()> {
        let (dst, src) = if upload {
            (&self.device_memory, &self.upload.resource)
        } else {
            (&self.readback.resource, &self.device_memory)
        };
        self.queue
            .copy(dst, src, offset, bytes)
            .map_err(|error| format!("{}: {error}", self.luid))
    }

    /// One full directional transfer, including its completion fence.
    pub fn host(&mut self, upload: bool) -> GpuResult<()> {
        self.submit(upload, 0, self.bytes)?;
        self.wait()
    }

    /// One directional relay over the smaller of the two allocations.
    /// Double-buffer readback and upload using disjoint windows of each
    /// staging heap. D2H for n+1 overlaps CPU n and H2D n-1.
    pub fn relay(&mut self, dest: &mut Self) -> GpuResult<()> {
        if self.luid.eq_ignore_ascii_case(&dest.luid) {
            return Err("cross-GPU transfer requires distinct LUIDs".into());
        }
        // A failed relay on a different source could still have pending
        // writes on this destination when the caller retries.
        dest.wait()?;
        let bytes = self.bytes.min(dest.bytes);
        let stride = (bytes / 2).min(16 * MIB);
        self.submit(false, 0, stride)?;
        let mut offset = 0;
        while offset < bytes {
            let len = (bytes - offset).min(stride);
            self.wait()?;
            let next = offset + len;
            if next < bytes {
                self.submit(false, next, (bytes - next).min(stride))?;
            }
            self.readback
                .relay(&mut dest.upload, offset as usize, len as usize);
            dest.submit(true, offset, len)?;
            offset = next;
        }
        dest.wait()
    }
}
