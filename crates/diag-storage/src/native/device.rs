//! Synchronous storage transport. The disk handle is never exposed, even to
//! the scan engine. Every IOCTL packet originates from one closed request enum.
use std::io;
use std::mem::offset_of;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_READ_DATA, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_WRITE_DATA, OPEN_EXISTING,
};
use windows::Win32::Storage::IscsiDisc::{
    ATA_FLAGS_DATA_IN, ATA_PASS_THROUGH_EX, IOCTL_ATA_PASS_THROUGH,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::*;
use windows::core::PCWSTR;

use super::decode::{dword, invalid};

pub(super) struct Device(HANDLE);

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: the sole owner of a successful synchronous CreateFileW call.
        // All associated DeviceIoControl calls completed before this drop.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

#[derive(Clone, Copy)]
pub(super) enum Ata {
    Attributes,
    Thresholds,
    TestLog,
}

impl Ata {
    fn registers(self) -> [u8; 8] {
        let (feature, number) = match self {
            Self::Attributes => (0xd0, 0),
            Self::Thresholds => (0xd1, 0),
            Self::TestLog => (0xd5, 6),
        };
        [feature, 1, number, 0x4f, 0xc2, 0, 0xb0, 0]
    }
}

#[derive(Clone, Copy)]
pub(super) enum Nvme {
    Identify,
    Smart,
    Errors,
    TestLog,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AtaPage {
    Identify,
    LogDirectory,
    SupportedStatistics,
    GeneralStatistics,
}

impl AtaPage {
    fn parameters(self) -> (STORAGE_PROTOCOL_ATA_DATA_TYPE, u32, u32) {
        match self {
            Self::Identify => (AtaDataTypeIdentify, 0, 0),
            Self::LogDirectory => (AtaDataTypeLogPage, 0, 0),
            Self::SupportedStatistics => (AtaDataTypeLogPage, 4, 0),
            Self::GeneralStatistics => (AtaDataTypeLogPage, 4, 1),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Request {
    Number,
    Geometry,
    Identity,
    Adapter,
    Alignment,
    SeekPenalty,
    Temperature,
    PredictFailure,
    Nvme(Nvme, bool),
    AtaProperty(AtaPage),
    Receive(Ata),
    Ata(Ata),
    AtaShortTest,
    NvmeShortTest,
}

const ATA_HEADER: usize = size_of::<ATA_PASS_THROUGH_EX>();
const ATA_REGS: usize = offset_of!(ATA_PASS_THROUGH_EX, CurrentTaskFile);
const SMART_IN: usize = offset_of!(SENDCMDINPARAMS, bBuffer);
const SMART_OUT: usize = offset_of!(SENDCMDOUTPARAMS, bBuffer);
const PROTOCOL_HEADER: usize = size_of::<STORAGE_PROTOCOL_DATA_DESCRIPTOR>();
const NVME_COMMAND: usize = offset_of!(STORAGE_PROTOCOL_COMMAND, Command);

fn put_u32(buffer: &mut [u8], at: usize, value: u32) {
    // Only used with compile-time offsets into our own zeroed packet headers.
    buffer[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn property(id: STORAGE_PROPERTY_ID) -> Vec<u8> {
    let mut packet = vec![0; size_of::<STORAGE_PROPERTY_QUERY>()];
    put_u32(&mut packet, 0, id.0 as u32);
    packet
}

fn nvme_query(page: Nvme, adapter: bool) -> Vec<u8> {
    let (kind, id, length) = match page {
        Nvme::Identify => (NVMeDataTypeIdentify, 1, 4096),
        Nvme::Smart => (NVMeDataTypeLogPage, 2, 512),
        // One 512-byte page gives the eight latest 64-byte error descriptors.
        Nvme::Errors => (NVMeDataTypeLogPage, 1, 512),
        // StorNVMe can reject a partial 512-byte request with ERROR_INVALID_FUNCTION.
        Nvme::TestLog => (NVMeDataTypeLogPage, 6, super::decode::TEST_LOG_BYTES),
    };
    protocol_query(ProtocolTypeNvme, kind.0 as u32, id, 0, length, adapter)
}

fn protocol_query(
    protocol: STORAGE_PROTOCOL_TYPE,
    kind: u32,
    id: u32,
    subvalue: u32,
    length: usize,
    adapter: bool,
) -> Vec<u8> {
    let mut q = property(if adapter {
        StorageAdapterProtocolSpecificProperty
    } else {
        StorageDeviceProtocolSpecificProperty
    });
    q.resize(PROTOCOL_HEADER + length, 0);
    put_u32(&mut q, 8, protocol.0 as u32);
    put_u32(&mut q, 12, kind);
    put_u32(&mut q, 16, id);
    put_u32(&mut q, 20, subvalue);
    put_u32(
        &mut q,
        24,
        size_of::<STORAGE_PROTOCOL_SPECIFIC_DATA>() as u32,
    );
    put_u32(&mut q, 28, length as u32);
    q
}

fn nvme_short_test() -> Vec<u8> {
    // winioctl.h STORAGE_PROTOCOL_COMMAND, nvme.h NVME_COMMAND. No data-out,
    // only Device Self-test (14h), STC=1 non-destructive short operation.
    let mut packet = vec![0; NVME_COMMAND + 64 + 64];
    put_u32(&mut packet, 0, STORAGE_PROTOCOL_STRUCTURE_VERSION);
    put_u32(&mut packet, 4, size_of::<STORAGE_PROTOCOL_COMMAND>() as u32);
    put_u32(&mut packet, 8, ProtocolTypeNvme.0 as u32);
    // Leave the adapter flag clear. Per winioctl.h, the driver selects
    // the namespace of this PhysicalDrive, never the all-namespace ID.
    put_u32(&mut packet, 24, 64);
    put_u32(&mut packet, 28, 64);
    put_u32(&mut packet, 40, 10);
    put_u32(&mut packet, 44, (NVME_COMMAND + 64) as u32);
    put_u32(
        &mut packet,
        56,
        STORAGE_PROTOCOL_SPECIFIC_NVME_ADMIN_COMMAND,
    );
    packet[NVME_COMMAND] = 0x14;
    put_u32(&mut packet, NVME_COMMAND + 40, 1);
    packet
}

fn ata_header() -> Vec<u8> {
    // Pass-through reads take a header as input. Only output includes data.
    let mut packet = vec![0; ATA_HEADER];
    packet[..2].copy_from_slice(&(ATA_HEADER as u16).to_le_bytes());
    put_u32(&mut packet, 12, 10);
    packet
}

fn decode_receive(output: &[u8]) -> io::Result<&[u8]> {
    let size = dword(output, 0)? as usize;
    if size < 512 || size > output.len().saturating_sub(SMART_OUT) {
        return Err(invalid());
    }
    if output[offset_of!(SENDCMDOUTPARAMS, DriverStatus)] != 0 {
        return Err(io::Error::other("SmartReceiveFailed"));
    }
    // READ LOG may return a padded sector. Never include padding in the checksum.
    Ok(&output[SMART_OUT..SMART_OUT + 512])
}

impl Request {
    fn packet(self) -> (u32, Vec<u8>, usize) {
        let query = |p, len| (IOCTL_STORAGE_QUERY_PROPERTY, property(p), len);
        let same = |code, packet: Vec<u8>| {
            let len = packet.len();
            (code, packet, len)
        };
        match self {
            Self::Number => (IOCTL_STORAGE_GET_DEVICE_NUMBER, Vec::new(), 12),
            Self::Geometry => (IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, Vec::new(), 1024),
            Self::PredictFailure => (IOCTL_STORAGE_PREDICT_FAILURE, Vec::new(), 516),
            Self::Identity => query(StorageDeviceProperty, 65536),
            Self::Adapter => query(StorageAdapterProperty, 512),
            Self::Alignment => query(StorageAccessAlignmentProperty, 64),
            Self::SeekPenalty => query(StorageDeviceSeekPenaltyProperty, 64),
            Self::Temperature => query(StorageDeviceTemperatureProperty, 4096),
            Self::Nvme(page, adapter) => {
                same(IOCTL_STORAGE_QUERY_PROPERTY, nvme_query(page, adapter))
            }
            Self::AtaProperty(page) => {
                let (kind, log, number) = page.parameters();
                same(
                    IOCTL_STORAGE_QUERY_PROPERTY,
                    protocol_query(ProtocolTypeAta, kind.0 as u32, log, number, 512, false),
                )
            }
            Self::Receive(op) => {
                let mut input = vec![0; SMART_IN];
                put_u32(&mut input, 0, 512);
                let regs = offset_of!(SENDCMDINPARAMS, irDriveRegs);
                input[regs..regs + 8].copy_from_slice(&op.registers());
                // ntdddisk.h specifies the larger SENDCMDINPARAMS prefix for
                // READ LOG output capacity. The data still starts at SMART_OUT.
                let prefix = if matches!(op, Ata::TestLog) {
                    SMART_IN.max(SMART_OUT)
                } else {
                    SMART_OUT
                };
                (SMART_RCV_DRIVE_DATA_EX, input, prefix + 512)
            }
            Self::Ata(op) => {
                let mut packet = ata_header();
                packet[2..4].copy_from_slice(&(ATA_FLAGS_DATA_IN as u16).to_le_bytes());
                put_u32(&mut packet, 8, 512);
                let offset = offset_of!(ATA_PASS_THROUGH_EX, DataBufferOffset);
                packet[offset..offset + size_of::<usize>()]
                    .copy_from_slice(&ATA_HEADER.to_le_bytes());
                packet[ATA_REGS..ATA_REGS + 8].copy_from_slice(&op.registers());
                (IOCTL_ATA_PASS_THROUGH, packet, ATA_HEADER + 512)
            }
            Self::AtaShortTest => {
                let mut packet = ata_header();
                packet[ATA_REGS..ATA_REGS + 8]
                    .copy_from_slice(&[0xd4, 0, 1, 0x4f, 0xc2, 0, 0xb0, 0]);
                same(IOCTL_ATA_PASS_THROUGH, packet)
            }
            Self::NvmeShortTest => same(IOCTL_STORAGE_PROTOCOL_COMMAND, nvme_short_test()),
        }
    }
}

fn decode_protocol(bytes: &[u8], request: Request) -> io::Result<&[u8]> {
    let (protocol, kind) = match request {
        Request::Nvme(Nvme::Identify, _) => (ProtocolTypeNvme, NVMeDataTypeIdentify.0),
        Request::Nvme(_, _) => (ProtocolTypeNvme, NVMeDataTypeLogPage.0),
        Request::AtaProperty(page) => {
            let (kind, _, _) = page.parameters();
            (ProtocolTypeAta, kind.0)
        }
        _ => return Err(invalid()),
    };
    if dword(bytes, 0)? as usize != PROTOCOL_HEADER
        || dword(bytes, 4)? as usize != PROTOCOL_HEADER
        || dword(bytes, 8)? != protocol.0 as u32
        || dword(bytes, 12)? != kind as u32
    {
        return Err(invalid());
    }
    // ProtocolDataOffset is relative to the ProtocolSpecificData field, not
    // to the leading Version/Size bytes. Require the complete reported extent.
    let start = (dword(bytes, 24)? as usize)
        .checked_add(8)
        .ok_or_else(invalid)?;
    let length = dword(bytes, 28)? as usize;
    if start < PROTOCOL_HEADER || length == 0 {
        return Err(invalid());
    }
    bytes
        .get(start..)
        .and_then(|tail| tail.get(..length))
        .ok_or_else(invalid)
}

impl Device {
    pub(super) fn interface(path: &[u16]) -> io::Result<Self> {
        Self::open(path, 0)
    }

    pub(super) fn metadata(index: u32) -> io::Result<Self> {
        Self::open(&physical_path(index), 0)
    }

    pub(super) fn smart_control(index: u32) -> io::Result<Self> {
        // The SDK defines both IOCTL_ATA_PASS_THROUGH and
        // IOCTL_STORAGE_PROTOCOL_COMMAND with FILE_READ_ACCESS | FILE_WRITE_ACCESS.
        // This restricted control handle cannot be converted to a block reader
        // or writer. Only packet() above determines what reaches the kernel.
        Self::open(&physical_path(index), FILE_READ_DATA.0 | FILE_WRITE_DATA.0)
    }

    fn open(path: &[u16], access: u32) -> io::Result<Self> {
        if path.last() != Some(&0) {
            return Err(invalid());
        }
        // SAFETY: path is terminated and live for the call. OPEN_EXISTING
        // cannot create an object, no asynchronous or retained parameters.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )?
        };
        Ok(Self(handle))
    }

    pub(super) fn query(&self, request: Request) -> io::Result<Vec<u8>> {
        let (code, input, capacity) = request.packet();
        let mut output = vec![0u8; capacity];
        let mut written = 0;
        // SAFETY: synchronous handle, METHOD_BUFFERED commands only. Distinct
        // initialized buffers of the advertised lengths (max 64 KiB) and count
        // are live until return. Neither buffer is retained by the kernel.
        unsafe {
            DeviceIoControl(
                self.0,
                code,
                (!input.is_empty()).then_some(input.as_ptr().cast()),
                input.len() as u32,
                Some(output.as_mut_ptr().cast()),
                capacity as u32,
                Some(&mut written),
                None,
            )?;
        }
        if written as usize > capacity {
            return Err(invalid());
        }
        output.truncate(written as usize);
        match request {
            Request::Receive(_) => return Ok(decode_receive(&output)?.to_vec()),
            Request::Ata(_) | Request::AtaShortTest => {
                let status = output.get(ATA_REGS + 6).ok_or_else(invalid)?;
                if status & 0xa1 != 0 {
                    return Err(io::Error::other(format!("AtaStatus0x{status:02X}")));
                }
                if matches!(request, Request::Ata(_)) {
                    if dword(&output, 8)? != 512 || output.len() < ATA_HEADER + 512 {
                        return Err(invalid());
                    }
                    output.drain(..ATA_HEADER);
                }
            }
            Request::NvmeShortTest => {
                if dword(&output, 16)? != STORAGE_PROTOCOL_STATUS_SUCCESS
                    || dword(&output, 20)? != 0
                {
                    return Err(io::Error::other("NvmeCommandRejected"));
                }
            }
            Request::Nvme(..) | Request::AtaProperty(_) => {
                return Ok(decode_protocol(&output, request)?.to_vec());
            }
            _ => {}
        }
        Ok(output)
    }

    pub(super) fn nvme(&self, page: Nvme) -> io::Result<Vec<u8>> {
        let adapter = matches!(page, Nvme::Identify);
        self.query(Request::Nvme(page, adapter)).or_else(|err| {
            if adapter {
                Err(err)
            } else {
                self.query(Request::Nvme(page, true))
            }
        })
    }
}

fn physical_path(index: u32) -> Vec<u16> {
    format!(r"\\.\PhysicalDrive{index}")
        .encode_utf16()
        .chain([0])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_test_requests_the_complete_nvme_log_for_both_scopes() {
        for adapter in [false, true] {
            let (_, input, capacity) = Request::Nvme(Nvme::TestLog, adapter).packet();
            assert_eq!(dword(&input, 16).unwrap(), 6);
            assert_eq!(dword(&input, 28).unwrap(), 4 + 20 * 28);
            assert_eq!(capacity, PROTOCOL_HEADER + 564);
            assert_eq!(input.len(), capacity);
        }
    }

    #[test]
    fn ata_read_pass_through_has_only_header_input_and_a_separate_data_output() {
        for op in [Ata::Attributes, Ata::Thresholds, Ata::TestLog] {
            let (_, input, capacity) = Request::Ata(op).packet();
            assert_eq!(input.len(), ATA_HEADER);
            assert_eq!(capacity, ATA_HEADER + 512);
        }
    }

    #[test]
    fn receive_on_metadata_handle_only_issues_fixed_data_in_commands() {
        for (op, feature, sector, capacity) in [
            (Ata::Attributes, 0xd0, 0, 528),
            (Ata::Thresholds, 0xd1, 0, 528),
            (Ata::TestLog, 0xd5, 6, 544),
        ] {
            let (code, input, output) = Request::Receive(op).packet();
            assert_eq!(code, SMART_RCV_DRIVE_DATA_EX);
            assert_eq!(input.len(), 32);
            assert_eq!(output, capacity);
            assert_eq!(dword(&input, 0).unwrap(), 512);
            assert_eq!(&input[4..12], &[feature, 1, sector, 0x4f, 0xc2, 0, 0xb0, 0]);
            assert!(input[12..].iter().all(|&b| b == 0));
        }
    }

    #[test]
    fn receive_validates_driver_status_and_excludes_log_padding() {
        for size in [512, 528] {
            let mut bytes = vec![0; 16 + size];
            put_u32(&mut bytes, 0, size as u32);
            bytes[16] = 1;
            bytes[527] = 255;
            bytes[528..].fill(0xff);
            assert_eq!(decode_receive(&bytes).unwrap(), &bytes[16..528]);
            for end in 0..bytes.len() {
                assert!(decode_receive(&bytes[..end]).is_err());
            }
            bytes[4] = 1;
            assert!(decode_receive(&bytes).is_err());
            bytes[4] = 0;
            put_u32(&mut bytes, 0, 511);
            assert!(decode_receive(&bytes).is_err());
        }
    }

    #[test]
    fn only_data_in_and_fixed_short_control_packets_are_possible() {
        for (command, feature, number) in [
            (Ata::Attributes, 0xd0, 0),
            (Ata::Thresholds, 0xd1, 0),
            (Ata::TestLog, 0xd5, 6),
        ] {
            let (_, p, _) = Request::Ata(command).packet();
            assert_eq!(p.len(), ATA_HEADER);
            assert_eq!(&p[2..4], &[2, 0]);
            assert_eq!(
                &p[ATA_REGS..ATA_HEADER],
                &[feature, 1, number, 0x4f, 0xc2, 0, 0xb0, 0]
            );
            assert_eq!(dword(&p, 8).unwrap(), 512);
        }
        let (_, short, _) = Request::AtaShortTest.packet();
        assert_eq!(&short[ATA_REGS..], &[0xd4, 0, 1, 0x4f, 0xc2, 0, 0xb0, 0]);
        assert_eq!(&short[2..4], &[0, 0]);
        assert_eq!(dword(&short, 8).unwrap(), 0);
        let nvme = nvme_short_test();
        assert_eq!(nvme[NVME_COMMAND], 0x14);
        assert_eq!(dword(&nvme, 12).unwrap(), 0);
        assert_eq!(dword(&nvme, NVME_COMMAND + 4).unwrap(), 0);
        assert_eq!(dword(&nvme, NVME_COMMAND + 40).unwrap(), 1);
        assert_eq!(dword(&nvme, 32).unwrap(), 0);
        assert_eq!(dword(&nvme, 48).unwrap(), 0);
    }

    #[test]
    fn protocol_offsets_are_relative_and_bounded() {
        let mut packet = nvme_query(Nvme::Smart, false);
        assert_eq!(
            dword(&packet, 0).unwrap(),
            StorageDeviceProtocolSpecificProperty.0 as u32
        );
        assert_eq!(dword(&packet, 16).unwrap(), 2);
        put_u32(&mut packet, 0, PROTOCOL_HEADER as u32);
        put_u32(&mut packet, 4, PROTOCOL_HEADER as u32);
        let request = Request::Nvme(Nvme::Smart, false);
        assert_eq!(decode_protocol(&packet, request).unwrap().len(), 512);
        for bad in [0, 39, 41, u32::MAX] {
            put_u32(&mut packet, 24, bad);
            assert!(decode_protocol(&packet, request).is_err());
        }
    }

    #[test]
    fn ata_statistics_only_use_fixed_device_scoped_queries() {
        for (page, kind, log, number) in [
            (AtaPage::Identify, 1, 0, 0),
            (AtaPage::LogDirectory, 2, 0, 0),
            (AtaPage::SupportedStatistics, 2, 4, 0),
            (AtaPage::GeneralStatistics, 2, 4, 1),
        ] {
            let request = Request::AtaProperty(page);
            let (code, mut packet, capacity) = request.packet();
            assert_eq!(code, IOCTL_STORAGE_QUERY_PROPERTY);
            assert_eq!(
                dword(&packet, 0).unwrap(),
                StorageDeviceProtocolSpecificProperty.0 as u32
            );
            assert_eq!(dword(&packet, 8).unwrap(), ProtocolTypeAta.0 as u32);
            assert_eq!(dword(&packet, 12).unwrap(), kind);
            assert_eq!(dword(&packet, 16).unwrap(), log);
            assert_eq!(dword(&packet, 20).unwrap(), number);
            assert_eq!(dword(&packet, 28).unwrap(), 512);
            assert_eq!(capacity, PROTOCOL_HEADER + 512);
            put_u32(&mut packet, 0, PROTOCOL_HEADER as u32);
            put_u32(&mut packet, 4, PROTOCOL_HEADER as u32);
            assert_eq!(decode_protocol(&packet, request).unwrap().len(), 512);
            assert!(decode_protocol(&packet, Request::Nvme(Nvme::Smart, false)).is_err());
        }
    }
}
