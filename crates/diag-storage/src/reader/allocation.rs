//! Partition-relative LCNs translated to physical byte offsets. Keep a
//! single bitmap page in memory, even for heavily fragmented multi-TB disks.
use super::{Handle, win_error};
use std::{io, mem::offset_of, ops::Range};

use windows::{
    Win32::{
        Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_FILES, HANDLE},
        Storage::FileSystem::{
            FindFirstVolumeW, FindNextVolumeW, FindVolumeClose, GetDiskFreeSpaceW,
            GetVolumeInformationW, GetVolumePathNamesForVolumeNameW,
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
        },
        System::{
            IO::DeviceIoControl,
            Ioctl::{
                DISK_EXTENT, DRIVE_LAYOUT_INFORMATION_EX, FSCTL_GET_RETRIEVAL_POINTER_BASE,
                FSCTL_GET_VOLUME_BITMAP, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, PARTITION_INFORMATION_EX,
                VOLUME_BITMAP_BUFFER, VOLUME_DISK_EXTENTS,
            },
        },
    },
    core::HSTRING,
};

const BAD: io::ErrorKind = io::ErrorKind::InvalidData;
const PAGE_SIZE: usize = 64 * 1024;

// Only these synchronous metadata queries are available on volume handles.
enum Query {
    Layout,
    Extents,
    ClusterBase,
    Bitmap(u64),
}

fn query<'a>(device: &Handle, query: Query, output: &'a mut [u8]) -> io::Result<&'a [u8]> {
    let (code, start) = match query {
        Query::Layout => (IOCTL_DISK_GET_DRIVE_LAYOUT_EX, None),
        Query::Extents => (IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, None),
        Query::ClusterBase => (FSCTL_GET_RETRIEVAL_POINTER_BASE, None),
        Query::Bitmap(lcn) => (FSCTL_GET_VOLUME_BITMAP, Some(lcn)),
    };
    let mut used = 0u32;
    let size = u32::try_from(output.len()).map_err(|_| BAD)?;
    // SAFETY: non-overlapped read-only handle. The optional LCN is the
    // complete STARTING_LCN_INPUT_BUFFER. The output and count are disjoint,
    // writable for their advertised lengths and live until synchronous return.
    let result = unsafe {
        DeviceIoControl(
            device.0,
            code,
            start.as_ref().map(|n| std::ptr::from_ref(n).cast()),
            if start.is_some() { 8 } else { 0 },
            Some(output.as_mut_ptr().cast()),
            size,
            Some(&mut used),
            None,
        )
    };
    if let Err(error) = result
        && (code != FSCTL_GET_VOLUME_BITMAP || error.code() != ERROR_MORE_DATA.to_hresult())
    {
        return Err(win_error(error));
    }
    output.get(..used as usize).ok_or_else(|| BAD.into())
}

fn field<const N: usize>(data: &[u8], offset: usize) -> io::Result<[u8; N]> {
    data.get(offset..)
        .and_then(|b| b.first_chunk())
        .copied()
        .ok_or_else(|| BAD.into())
}

fn positive(data: &[u8], offset: usize) -> io::Result<u64> {
    u64::try_from(i64::from_le_bytes(field(data, offset)?)).map_err(|_| BAD.into())
}

fn partition_ranges(data: &[u8], total: u64, sector: u64) -> io::Result<Vec<Range<u64>>> {
    type Entry = PARTITION_INFORMATION_EX;
    let count = u32::from_le_bytes(field(
        data,
        offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionCount),
    )?) as usize;
    let table = data
        .get(offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionEntry)..)
        .ok_or(BAD)?;
    let (entries, _) = table.as_chunks::<{ size_of::<Entry>() }>();
    let mut partitions = Vec::new();
    for entry in entries.get(..count).ok_or(BAD)? {
        let number = u32::from_le_bytes(field(entry, offset_of!(Entry, PartitionNumber))?);
        if number == 0 {
            continue; // unused MBR slots and extended containers
        }
        let start = positive(entry, offset_of!(Entry, StartingOffset))?;
        let length = positive(entry, offset_of!(Entry, PartitionLength))?;
        let end = start.checked_add(length).ok_or(BAD)?;
        if length == 0
            || end > total
            || !start.is_multiple_of(sector)
            || !length.is_multiple_of(sector)
        {
            return Err(BAD.into());
        }
        partitions.push(start..end);
    }
    partitions.sort_unstable_by_key(|p| p.start);
    if partitions.is_empty() || partitions.windows(2).any(|p| p[0].end > p[1].start) {
        return Err(BAD.into());
    }
    Ok(partitions)
}

fn extent(data: &[u8], index: u32) -> io::Result<Range<u64>> {
    // Striped / spanned volumes are not linearly mappable. Unmatched
    // partitions will receive the ordinary full-read fallback below.
    if u32::from_le_bytes(field(data, 0)?) != 1 {
        return Err(BAD.into());
    }
    let d = data
        .get(offset_of!(VOLUME_DISK_EXTENTS, Extents)..)
        .ok_or(BAD)?;
    if u32::from_le_bytes(field(d, offset_of!(DISK_EXTENT, DiskNumber))?) != index {
        return Err(BAD.into());
    }
    let start = positive(d, offset_of!(DISK_EXTENT, StartingOffset))?;
    let length = positive(d, offset_of!(DISK_EXTENT, ExtentLength))?;
    Ok(start..start.checked_add(length).ok_or(BAD)?)
}

struct VolumeSearch(HANDLE);
impl Drop for VolumeSearch {
    fn drop(&mut self) {
        // SAFETY: sole owner of the successful FindFirstVolumeW search.
        let _ = unsafe { FindVolumeClose(self.0) };
    }
}

fn wide_text(data: &[u16]) -> io::Result<String> {
    let n = data.iter().position(|&x| x == 0).ok_or(BAD)?;
    String::from_utf16(&data[..n]).map_err(|_| BAD.into())
}

struct Partition {
    bytes: Range<u64>,
    bitmap: Option<Bitmap>,
}

struct Bitmap {
    volume: Handle,
    base: u64,
    cluster: u64,
    total_clusters: Option<u64>,
}

impl Bitmap {
    fn open(root: &str, volume: Handle, start: u64, sector: u64) -> io::Result<Self> {
        let name = HSTRING::from(root);
        let mut mounts = [0u16; 1024];
        let mut returned = 0;
        // SAFETY: GUID root with trailing separator, stack array and count
        // are disjoint and only borrowed for the call.
        unsafe { GetVolumePathNamesForVolumeNameW(&name, Some(&mut mounts), &mut returned) }
            .map_err(win_error)?;
        if mounts[0] == 0 {
            return Err(BAD.into());
        }
        let mut fs = [0u16; 32];
        // SAFETY: filesystem name is a bounded UTF-16 output, no other outputs.
        unsafe { GetVolumeInformationW(&name, None, None, None, None, Some(&mut fs)) }
            .map_err(win_error)?;
        let fs = wide_text(&fs)?;
        if !matches!(fs.as_str(), "NTFS" | "FAT" | "FAT32" | "exFAT") {
            return Err(BAD.into());
        }
        let mut sectors_per_cluster = 0;
        let mut bytes_per_sector = 0;
        // SAFETY: live root and different writable DWORD outputs.
        unsafe {
            GetDiskFreeSpaceW(
                &name,
                Some(&mut sectors_per_cluster),
                Some(&mut bytes_per_sector),
                None,
                None,
            )
        }
        .map_err(win_error)?;
        let unit = u64::from(bytes_per_sector);
        let cluster = u64::from(sectors_per_cluster) * unit;
        if !cluster.is_power_of_two() || !cluster.is_multiple_of(sector) {
            return Err(BAD.into());
        }
        // FAT has reserved sectors before the cluster heap. FileAreaOffset
        // is expressed in filesystem sectors, not bytes or physical LBAs.
        let mut base_buffer = [0u8; 8];
        let first = match query(&volume, Query::ClusterBase, &mut base_buffer) {
            Ok(bytes) => positive(bytes, 0)?,
            Err(_) if fs == "NTFS" => 0,
            Err(e) => return Err(e),
        };
        let base = start
            .checked_add(first.checked_mul(unit).ok_or(BAD)?)
            .ok_or(BAD)?;
        if !base.is_multiple_of(sector) {
            return Err(BAD.into());
        }
        Ok(Self {
            volume,
            base,
            cluster,
            total_clusters: None,
        })
    }
}

fn bind_volumes(parts: &mut [Partition], index: u32, sector: u64) -> io::Result<()> {
    let mut root = [0u16; 128];
    // SAFETY: initialized bounded stack buffer, borrowed only during the call.
    let search = VolumeSearch(unsafe { FindFirstVolumeW(&mut root) }.map_err(win_error)?);
    loop {
        let name = wide_text(&root)?;
        if let Some(path) = name.strip_suffix('\\')
            && let Ok(handle) = Handle::read_only(path, Default::default())
            && let Ok(bytes) = query(
                &handle,
                Query::Extents,
                &mut [0; size_of::<VOLUME_DISK_EXTENTS>()],
            )
            && let Ok(range) = extent(bytes, index)
            && let Some(part) = parts.iter_mut().find(|part| part.bytes == range)
        {
            part.bitmap = Bitmap::open(&name, handle, range.start, sector).ok();
        }
        // SAFETY: valid search handle and bounded reusable output buffer.
        match unsafe { FindNextVolumeW(search.0, &mut root) } {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_NO_MORE_FILES.to_hresult() => return Ok(()),
            Err(e) => return Err(win_error(e)),
        }
    }
}

#[derive(Default)]
struct Page {
    base: u64,
    lcns: Range<u64>,
    bits: Vec<u8>,
}

impl Page {
    fn load(&mut self, buf: &[u8], base: u64, requested: u64, capacity: u64) -> io::Result<u64> {
        let start = positive(buf, offset_of!(VOLUME_BITMAP_BUFFER, StartingLcn))?;
        let size = positive(buf, offset_of!(VOLUME_BITMAP_BUFFER, BitmapSize))?;
        let bits = buf
            .get(offset_of!(VOLUME_BITMAP_BUFFER, Buffer)..)
            .ok_or(BAD)?;
        let total = start.checked_add(size).ok_or(BAD)?;
        let valid = size.min(bits.len() as u64 * 8);
        // The filesystem may return an earlier, page-aligned LCN. Requiring
        // coverage of the requested bit prevents loops on short replies.
        if total > capacity || !(start..start + valid).contains(&requested) {
            return Err(BAD.into());
        }
        self.base = base;
        self.lcns = start..start + valid;
        self.bits.clear();
        self.bits.extend_from_slice(bits);
        Ok(total)
    }

    fn run(&self, from: u64) -> io::Result<(u64, bool)> {
        if !self.lcns.contains(&from) {
            return Err(BAD.into());
        }
        let bit = (from - self.lcns.start) as usize;
        let byte = *self.bits.get(bit / 8).ok_or(BAD)?;
        let used = (byte >> (bit % 8)) & 1 != 0;
        let mut n = bit;
        for &byte in &self.bits[bit / 8..] {
            let shift = n % 8;
            let bits = (if used { byte } else { !byte }) >> shift;
            let matching = bits.trailing_ones() as usize;
            n += matching;
            if matching + shift < 8 {
                break;
            }
        }
        Ok(((self.lcns.start + n as u64).min(self.lcns.end), used))
    }
}

pub(crate) struct AllocationMap {
    parts: Vec<Partition>,
    page: Page,
    cached_run: Option<(Range<u64>, bool)>,
}

fn fallback(warnings: &mut Vec<String>, range: &Range<u64>) {
    let warning = format!("BitmapFallback:{}-{}", range.start, range.end);
    if !warnings.contains(&warning) {
        warnings.push(warning);
    }
}

impl AllocationMap {
    /// The file system may have changed since the first pass. Retain the
    /// volume handles, but discard both layers of cached allocation data.
    pub(crate) fn begin_verification(&mut self) {
        self.cached_run = None;
        self.page = Page::default();
    }

    pub(crate) fn new(index: u32, sector: u32, total: u64, warnings: &mut Vec<String>) -> Self {
        let sector = u64::from(sector);
        let layout = Handle::read_only(&format!(r"\\.\PhysicalDrive{index}"), Default::default())
            .and_then(|disk| {
                let mut bytes = vec![0u8; 256 * 1024];
                partition_ranges(query(&disk, Query::Layout, &mut bytes)?, total, sector)
            });
        let mut parts = match layout {
            Ok(ranges) => {
                let mut parts: Vec<_> = ranges
                    .into_iter()
                    .map(|bytes| Partition {
                        bytes,
                        bitmap: None,
                    })
                    .collect();
                // Missing volumes or an interrupted enumeration leave only the
                // unmatched partitions in fallback mode.
                let _ = bind_volumes(&mut parts, index, sector);
                parts
            }
            Err(_) => vec![Partition {
                bytes: 0..total,
                bitmap: None,
            }],
        };
        for part in &mut parts {
            if part
                .bitmap
                .as_ref()
                .is_some_and(|map| map.base >= part.bytes.end)
            {
                part.bitmap = None;
            }
            if part.bitmap.is_none() {
                fallback(warnings, &part.bytes);
            }
        }
        Self {
            parts,
            page: Page::default(),
            cached_run: None,
        }
    }

    /// Return the exclusive end and allocation state of the extent at pos.
    /// A fallback always reads the rest of that partition, never skips it.
    pub(crate) fn span(&mut self, pos: u64, end: u64, warnings: &mut Vec<String>) -> (u64, bool) {
        if let Some((range, used)) = &self.cached_run
            && range.contains(&pos)
        {
            return (range.end.min(end), *used);
        }
        let idx = self.parts.partition_point(|p| p.bytes.end <= pos);
        let Some(part) = self.parts.get_mut(idx) else {
            return (end, false);
        };
        if pos < part.bytes.start {
            return (end.min(part.bytes.start), false);
        }
        let limit = part.bytes.end;
        if let Some(map) = &mut part.bitmap {
            match map.lookup(pos, limit, &mut self.page) {
                Ok((next, used)) if next > pos && next <= limit => {
                    self.cached_run = Some((pos..next, used));
                    return (next.min(end), used);
                }
                _ => {
                    part.bitmap = None;
                    fallback(warnings, &part.bytes);
                }
            }
        }
        (end.min(limit), true)
    }
}

impl Bitmap {
    fn lookup(&mut self, pos: u64, end: u64, page: &mut Page) -> io::Result<(u64, bool)> {
        if pos < self.base {
            return Ok((self.base, true)); // filesystem-reserved prefix
        }
        let lcn = (pos - self.base) / self.cluster;
        if self.total_clusters.is_some_and(|n| lcn >= n) {
            return Ok((end, true)); // trailing metadata or volume slack
        }
        if page.base != self.base || !page.lcns.contains(&lcn) {
            let mut bytes = vec![0u8; PAGE_SIZE];
            let data = query(&self.volume, Query::Bitmap(lcn), &mut bytes)?;
            let total = page.load(data, self.base, lcn, (end - self.base) / self.cluster)?;
            if self
                .total_clusters
                .is_some_and(|previous| total != previous)
            {
                return Err(BAD.into());
            }
            self.total_clusters = Some(total);
        }
        let (next, used) = page.run(lcn)?;
        Ok((self.base + self.cluster * next, used))
    }
}

#[cfg(test)]
mod tests;
