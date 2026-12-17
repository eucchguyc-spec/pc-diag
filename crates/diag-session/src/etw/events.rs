//! Provider-specific event layouts, checked before every read.
use super::super::{Frame, MAX_MODULES, Module, Peak, Source, Stream, Timeline, lock};
use std::sync::Mutex;
use windows::Win32::System::Diagnostics::Etw::{
    EVENT_HEADER, EVENT_HEADER_FLAG_32_BIT_HEADER, EVENT_RECORD,
};
use windows::core::GUID;

pub(super) const DXGI: GUID = GUID::from_u128(0xca11c036_0102_4a2d_a6ad_f03cfed5d3c9);
pub(super) const DXGKRNL: GUID = GUID::from_u128(0x802ec45a_1e99_4b83_9920_87c98277ba9d);
const PERFINFO: GUID = GUID::from_u128(0xce1dbfb4_137e_4da6_87b0_3f59aa102cbc);
const IMAGE: GUID = GUID::from_u128(0x2cb15d1d_5fc1_11d2_abe1_00a0c911f518);

pub(super) unsafe extern "system" fn callback(record: *mut EVENT_RECORD) {
    // SAFETY: ProcessTrace supplies an EVENT_RECORD valid for this callback.
    let Some(record) = (unsafe { record.as_ref() }) else {
        return;
    };
    // SAFETY: Trace owns the Arc backing UserContext until ProcessTrace
    // returns. Only a shared reference is constructed. All writes lock it.
    let Some(timeline) = (unsafe { record.UserContext.cast::<Mutex<Timeline>>().as_ref() }) else {
        return;
    };
    let data = if record.UserData.is_null() || record.UserDataLength == 0 {
        &[]
    } else {
        // SAFETY: ETW provides UserDataLength readable bytes. No pointer to
        // UserData escapes this callback. Fields may be unaligned.
        unsafe {
            std::slice::from_raw_parts(record.UserData.cast::<u8>(), record.UserDataLength as usize)
        }
    };
    // An unwind must never cross the Windows callback boundary.
    if std::panic::catch_unwind(|| consume(timeline, &record.EventHeader, data)).is_err() {
        lock(timeline).overflow = true;
    }
}

fn pointer(bytes: &[u8], width: usize) -> Option<u64> {
    match width {
        4 => Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?) as u64),
        8 => Some(u64::from_le_bytes(bytes.get(..8)?.try_into().ok()?)),
        _ => None,
    }
}

fn consume(timeline: &Mutex<Timeline>, header: &EVENT_HEADER, data: &[u8]) -> Option<()> {
    let id = header.EventDescriptor.Id;
    let op = header.EventDescriptor.Opcode;
    let qpc = header.TimeStamp;
    let width = if header.Flags as u32 & EVENT_HEADER_FLAG_32_BIT_HEADER != 0 {
        4
    } else {
        8
    };
    match header.ProviderId {
        DXGI | DXGKRNL => {
            let pid = header.ProcessId;
            if pid <= 4 || pid == u32::MAX || pid == std::process::id() {
                return None;
            }
            let source = match (header.ProviderId, id) {
                (DXGI, 42 | 55) => {
                    // DXGI Present_Start and PresentMultiplaneOverlay_Start:
                    // pIDXGISwapChain, Flags, SyncInterval. Skip DXGI_PRESENT_TEST.
                    let flags = pointer(data.get(width..width + 8)?, 4)?;
                    if flags & 1 != 0 {
                        return None;
                    }
                    Source::DxgiChain(pointer(data, width)?)
                }
                (DXGKRNL, 184) => {
                    // Present_Info: hContext (u32), hWindow (pointer), then
                    // VidPnSourceId, FlipInterval, Flags, ReturnStatus (u32).
                    // NT_SUCCESS accepts only success and informational codes.
                    let status = pointer(data.get(width + 16..)?, 4)?;
                    if status & 0x8000_0000 != 0 {
                        return None;
                    }
                    Source::KernelWindow(pointer(data.get(4..)?, width)?)
                }
                _ => return None,
            };
            lock(timeline).present(Frame {
                qpc,
                stream: Stream { pid, source },
            });
        }
        PERFINFO if matches!(op, 50 | 66..=69) => {
            // PerfInfo ThreadedDPC, ISR (50 and 67 in Microsoft's PerfView
            // KernelTraceEventParser), DPC and TimerDPC. Both timestamps are QPC.
            let initial = i64::from_le_bytes(data.get(..8)?.try_into().ok()?);
            if initial <= 0 || initial >= qpc {
                return None;
            }
            let routine = pointer(data.get(8..)?, width)?;
            lock(timeline).dpc(
                qpc,
                Peak {
                    ticks: qpc - initial,
                    routine,
                },
            );
        }
        IMAGE if matches!(op, 3 | 4 | 10) && header.EventDescriptor.Version >= 2 => {
            // Image_Load v2 DCStart, DCEnd and load. ImageSize is SIZE_T.
            // Retain kernel ranges only, and never export paths or addresses.
            let base = pointer(data, width)?;
            if base >> (8 * width - 1) == 0 {
                return None;
            }
            let end = base.checked_add(pointer(data.get(width..)?, width)?)?;
            let path = data.get(32 + 3 * width..)?;
            let units: Vec<_> = path
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&b| u16::from_le_bytes(b))
                .take_while(|&u| u != 0)
                .collect();
            let name = units.rsplit(|&u| u == 92 || u == 47).next()?;
            if name.is_empty() || name.len() > 260 || base == end {
                return None;
            }
            let mut t = lock(timeline);
            if t.modules.len() < MAX_MODULES {
                t.modules.insert(
                    base,
                    Module {
                        end,
                        name: String::from_utf16_lossy(name),
                    },
                );
            } else {
                t.overflow = true;
            }
        }
        _ => return None,
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Diagnostics::Etw::EVENT_DESCRIPTOR;

    fn timeline() -> Mutex<Timeline> {
        Mutex::new(Timeline {
            hz: 1_000_000,
            origin: Some(1_000_000),
            ..Default::default()
        })
    }

    fn header(provider: GUID, id: u16, opcode: u8) -> EVENT_HEADER {
        EVENT_HEADER {
            ProviderId: provider,
            ProcessId: std::process::id() + 10,
            TimeStamp: 1_020_000,
            EventDescriptor: EVENT_DESCRIPTOR {
                Id: id,
                Opcode: opcode,
                Version: 2,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn present_filters_test_flag_and_validates_pointer_width() {
        let t = timeline();
        let mut h = header(DXGI, 42, 1);
        let mut bytes = [0u8; 16];
        bytes[0] = 42;
        assert!(consume(&t, &h, &bytes[..7]).is_none());
        bytes[8] = 1;
        assert!(consume(&t, &h, &bytes).is_none());
        h.Flags = EVENT_HEADER_FLAG_32_BIT_HEADER as u16;
        h.EventDescriptor.Id = 55;
        assert!(consume(&t, &h, &bytes).is_some());
        let data = lock(&t);
        assert_eq!(data.pending[0].stream.source, Source::DxgiChain(42));
    }

    #[test]
    fn kernel_present_validates_ntstatus_and_pointer_width() {
        for width in [4usize, 8] {
            let t = timeline();
            let mut h = header(DXGKRNL, 184, 0);
            if width == 4 {
                h.Flags = EVENT_HEADER_FLAG_32_BIT_HEADER as u16;
            }
            let hwnd = if width == 4 {
                0x1234u64
            } else {
                0xaaaa_bbbb_1234
            };
            let mut bytes = vec![0u8; width + 20];
            bytes[4..4 + width].copy_from_slice(&hwnd.to_le_bytes()[..width]);
            assert!(consume(&t, &h, &[]).is_none());
            assert!(consume(&t, &h, &bytes[..width + 19]).is_none());
            for status in [0x8000_0000u32, 0xc000_000d] {
                bytes[width + 16..].copy_from_slice(&status.to_le_bytes());
                assert!(consume(&t, &h, &bytes).is_none());
            }
            for status in [0u32, 0x4000_0001] {
                bytes[width + 16..].copy_from_slice(&status.to_le_bytes());
                assert!(consume(&t, &h, &bytes).is_some());
            }
            h.EventDescriptor.Id = 172;
            assert!(consume(&t, &h, &bytes).is_none());
            let data = lock(&t);
            assert_eq!(data.pending.len(), 2);
            assert_eq!(data.pending[0].stream.source, Source::KernelWindow(hwnd));
        }
    }

    #[test]
    fn raw_qpc_dpc_and_isr_use_exact_kernel_image_ranges() {
        let t = timeline();
        let base = 0xffff_f805_1234_0000u64;
        let mut image = vec![0; 56];
        image[0..8].copy_from_slice(&base.to_le_bytes());
        image[8..16].copy_from_slice(&0x1000u64.to_le_bytes());
        image.extend(
            "\\SystemRoot\\drivers\\USBXHCI.SYS\0"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        assert!(consume(&t, &header(IMAGE, 0, 3), &image).is_some());
        let mut data = [0u8; 20];
        data[..8].copy_from_slice(&1_018_500i64.to_le_bytes());
        data[8..16].copy_from_slice(&(base + 32).to_le_bytes());
        assert!(consume(&t, &header(PERFINFO, 0, 51), &data).is_none());
        for opcode in [50, 66, 67, 68, 69] {
            let h = header(PERFINFO, 0, opcode);
            assert!(consume(&t, &h, &data[..12]).is_none());
            assert!(consume(&t, &h, &data).is_some());
        }
        let mut t = lock(&t);
        let mut sample = diag_model::SessionSample {
            offset_ms: 100,
            ..Default::default()
        };
        t.tick(&mut sample, None, &mut None);
        assert_eq!(sample.max_dpc_driver.as_deref(), Some("USBXHCI.SYS"));
        assert_eq!(sample.max_dpc_us, Some(1500.));
    }
}
