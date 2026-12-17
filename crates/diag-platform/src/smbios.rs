//! Windows RawSMBIOSData envelope and DMTF DSP0134 types 0, 2 and 17.
use diag_model::{
    BaseboardInfo, BiosInfo, DiagnosticTag, MemoryDimmInfo, MemoryTopologyReport, PlatformReport,
};
use std::io;

// Bound memory use on bogus size returns, including the windows-rs usize -> DWORD conversion.
const MAX_FIRMWARE_BYTES: usize = 16 * 1024 * 1024;

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

#[cfg(windows)]
pub(crate) fn read() -> io::Result<PlatformReport> {
    use windows::Win32::System::SystemInformation::{
        FIRMWARE_TABLE_PROVIDER, GetSystemFirmwareTable,
    };

    let rsmb = FIRMWARE_TABLE_PROVIDER(u32::from_be_bytes(*b"RSMB"));
    let bytes = fetch(|buffer| {
        // SAFETY: None is the documented size query. Otherwise the bounded, initialized
        // slice is exclusively writable and lives through this synchronous call.
        let count = unsafe { GetSystemFirmwareTable(rsmb, 0, buffer) };
        if count == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(count as usize)
        }
    })?;
    parse_raw_smbios(&bytes)
}

#[cfg(any(windows, test))]
fn fetch(mut query: impl FnMut(Option<&mut [u8]>) -> io::Result<usize>) -> io::Result<Vec<u8>> {
    let mut size = query(None)?;
    for _ in 0..3 {
        if !(8..=MAX_FIRMWARE_BYTES).contains(&size) {
            return Err(invalid("RawSMBIOSData size"));
        }
        let mut bytes = vec![0; size];
        let count = query(Some(&mut bytes))?;
        if count <= size {
            bytes.truncate(count);
            return Ok(bytes);
        }
        // A larger return is the new required size. Discard any partial contents.
        size = count;
    }
    Err(invalid("RawSMBIOSData size changed"))
}

/// Parse the bytes returned for RSMB table 0, including its eight-byte Windows header.
/// Structural corruption returns InvalidData so a partial inventory cannot trigger tags.
pub fn parse_raw_smbios(bytes: &[u8]) -> io::Result<PlatformReport> {
    let (header, body) = bytes
        .split_at_checked(8)
        .ok_or_else(|| invalid("RawSMBIOSData header"))?;
    let length = dword(header, 4).ok_or_else(|| invalid("SMBIOS length"))? as usize;
    if !(1..=MAX_FIRMWARE_BYTES - 8).contains(&length) {
        return Err(invalid("SMBIOS length"));
    }
    let mut table = body.get(..length).ok_or_else(|| invalid("SMBIOS table"))?;
    let mut report = PlatformReport::default();
    let mut motherboard_seen = false;
    while !table.is_empty() {
        let (record, tail) = Record::take(table)?;
        table = tail;
        match record.kind {
            0 if report.bios.is_none() => {
                report.bios = Some(BiosInfo {
                    vendor: record.string(4).unwrap_or_default(),
                    version: record.string(5).unwrap_or_default(),
                    release_date: record.string(8).unwrap_or_default(),
                });
            }
            2 => {
                // Some firmware lists daughterboards before the system motherboard.
                let motherboard = record.fields.get(0x0d) == Some(&0x0a);
                if report.baseboard.is_none() || (motherboard && !motherboard_seen) {
                    report.baseboard = Some(BaseboardInfo {
                        manufacturer: record.string(4).unwrap_or_default(),
                        product: record.string(5).unwrap_or_default(),
                        version: record.string(6).unwrap_or_default(),
                    });
                    motherboard_seen = motherboard;
                }
            }
            // Logical non-volatile devices may duplicate physical memory (DSP0134 §7.18).
            17 if record.fields.get(0x12) != Some(&0x1f) => {
                report.memory.dimms.push(record.dimm()?);
            }
            127 => break,
            _ => {}
        }
    }
    if report
        .memory
        .dimms
        .iter()
        .any(|d| d.populated && d.capacity_bytes == 0)
    {
        report.warnings.push("SMBIOS:UnknownCapacity".into());
    }
    summarize(&mut report.memory)?;
    report.smbios_available = Some(true);
    Ok(report)
}

struct Record<'a> {
    kind: u8,
    fields: &'a [u8],
    strings: &'a [u8],
}

impl<'a> Record<'a> {
    fn take(bytes: &'a [u8]) -> io::Result<(Self, &'a [u8])> {
        let Some(&[kind, length, _, _]) = bytes.first_chunk::<4>() else {
            return Err(invalid("SMBIOS structure header"));
        };
        if length < 4 {
            return Err(invalid("SMBIOS structure length"));
        }
        let (fields, rest) = bytes
            .split_at_checked(usize::from(length))
            .ok_or_else(|| invalid("SMBIOS formatted area"))?;
        let end = rest
            .windows(2)
            .position(|pair| pair == [0, 0])
            .ok_or_else(|| invalid("SMBIOS string terminator"))?;
        // windows(2) guarantees both terminator bytes are in the slice.
        let (strings, terminator_and_tail) = rest.split_at(end);
        Ok((
            Self {
                kind,
                fields,
                strings,
            },
            &terminator_and_tail[2..],
        ))
    }

    fn string(&self, offset: usize) -> Option<String> {
        let index = self.fields.get(offset)?.checked_sub(1)?;
        let raw = self.strings.split(|&b| b == 0).nth(usize::from(index))?;
        let value = String::from_utf8_lossy(raw);
        let value = value.trim();
        (!value.is_empty()).then(|| value.to_owned())
    }

    fn speed(&self, normal: usize, extended: usize) -> Option<u32> {
        match word(self.fields, normal)? {
            0 => None,
            0xffff => extended_value(self.fields, extended),
            mts => Some(u32::from(mts)),
        }
    }

    fn dimm(&self) -> io::Result<MemoryDimmInfo> {
        let code = self
            .fields
            .get(0x12)
            .ok_or_else(|| invalid("SMBIOS memory device"))?;
        let size = word(self.fields, 0x0c).ok_or_else(|| invalid("SMBIOS memory size"))?;
        let mut dimm = MemoryDimmInfo {
            slot_locator: self.string(0x10).unwrap_or_default(),
            bank_locator: self.string(0x11).unwrap_or_default(),
            memory_type: memory_type(*code).into(),
            populated: size != 0,
            ..Default::default()
        };
        if dimm.populated {
            dimm.capacity_bytes = match size {
                0xffff => 0, // Installed, unknown capacity. Excluded from comparisons.
                0x7fff => u64::from(extended_value(self.fields, 0x1c).unwrap_or(0)) << 20,
                kib if kib & 0x8000 != 0 => u64::from(kib & 0x7fff) << 10,
                mib => u64::from(mib) << 20,
            };
            dimm.manufacturer = self.string(0x17);
            dimm.part_number = self.string(0x1a);
            dimm.rated_speed_mts = self.speed(0x15, 0x54);
            dimm.configured_speed_mts = self.speed(0x20, 0x58);
        }
        Ok(dimm)
    }
}

fn word(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(offset..)?.first_chunk()?))
}

fn dword(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(offset..)?.first_chunk()?))
}

fn extended_value(bytes: &[u8], offset: usize) -> Option<u32> {
    // The high bit is reserved for both extended size and the two extended speeds.
    let value = dword(bytes, offset)? & 0x7fff_ffff;
    (value != 0).then_some(value)
}

fn memory_type(code: u8) -> &'static str {
    match code {
        0x0f => "SDRAM",
        0x12 => "DDR",
        0x13 => "DDR2",
        0x18 => "DDR3",
        0x1a => "DDR4",
        0x1b => "LPDDR",
        0x1c => "LPDDR2",
        0x1d => "LPDDR3",
        0x1e => "LPDDR4",
        0x22 => "DDR5",
        0x23 => "LPDDR5",
        _ => "Unknown",
    }
}

fn differ<T: Eq>(mut values: impl Iterator<Item = T>) -> bool {
    values
        .next()
        .is_some_and(|first| values.any(|v| v != first))
}

fn at_base_clock(dimm: &MemoryDimmInfo) -> bool {
    let (Some(rated), Some(configured)) = (dimm.rated_speed_mts, dimm.configured_speed_mts) else {
        return false;
    };
    rated > configured
        && match dimm.memory_type.as_str() {
            "DDR4" => configured <= 2400,
            "DDR5" => configured <= 4800,
            _ => false,
        }
}

fn summarize(memory: &mut MemoryTopologyReport) -> io::Result<()> {
    let mut installed = memory.dimms.iter().filter(|d| d.populated);
    memory.total_slots = memory.dimms.len();
    memory.populated_slots = installed.clone().count();
    memory.total_capacity_bytes = installed
        .clone()
        .try_fold(0u64, |bytes, d| bytes.checked_add(d.capacity_bytes))
        .ok_or_else(|| invalid("SMBIOS capacity overflow"))?;
    if memory.populated_slots == 1 && memory.total_slots >= 2 {
        memory.tags.push(DiagnosticTag::SingleChannel);
    }
    if differ(
        installed
            .clone()
            .map(|d| d.capacity_bytes)
            .filter(|&n| n != 0),
    ) || differ(installed.clone().filter_map(|d| d.part_number.as_deref()))
        || differ(installed.clone().filter_map(|d| d.rated_speed_mts))
    {
        memory.tags.push(DiagnosticTag::DimmMismatch);
    }
    if installed.any(at_base_clock) {
        memory.tags.push(DiagnosticTag::RamBaseClock);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
