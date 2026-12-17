use super::{header, text};
use diag_model::DisplayOutputReport;
use windows::{
    Win32::{
        Devices::Display::*,
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, LUID},
        Graphics::Dxgi::{
            Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, CreateDXGIFactory1, IDXGIAdapter,
            IDXGIFactory4, IDXGIOutput2, IDXGIOutput6,
        },
        System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW},
    },
    core::{Interface, w},
};

pub(super) fn mpo_disabled(warnings: &mut Vec<String>) -> Option<bool> {
    let mut value = 0u32;
    let mut bytes = size_of::<u32>() as u32;
    // SAFETY: both registry strings are static and NUL terminated. The value
    // buffer holds exactly one DWORD, the only permitted registry type.
    let code = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Windows\Dwm"),
            w!("OverlayTestMode"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut bytes),
        )
    };
    match code {
        ERROR_SUCCESS if bytes == size_of::<u32>() as u32 => Some(value == 5),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Some(false),
        _ => {
            warnings.push(format!("OverlayTestMode={}", code.0));
            None
        }
    }
}

#[derive(Default)]
struct DxgiInfo {
    mpo: Option<bool>,
    hdr_active: Option<bool>,
}

pub(super) struct Outputs(Option<IDXGIFactory4>);

impl Outputs {
    pub(super) fn open() -> Self {
        // SAFETY: DXGI returns a managed COM interface on success. No
        // pointers to factory or output storage survive this inventory.
        Self(unsafe { CreateDXGIFactory1::<IDXGIFactory4>() }.ok())
    }

    pub(super) fn query(
        &self,
        display: &mut DisplayOutputReport,
        target: DISPLAYCONFIG_PATH_TARGET_INFO,
        unique: bool,
    ) {
        // A cloned GDI source can refer to multiple targets. Do not assign
        // another monitor's DXGI capabilities to one of those targets.
        let dxgi = if unique && !display.display_name.is_empty() {
            self.find(target.adapterId, &display.display_name)
                .unwrap_or_default()
        } else {
            DxgiInfo::default()
        };
        display.mpo_supported = dxgi.mpo;
        (display.hdr_supported, display.hdr_enabled) = hdr(target, dxgi.hdr_active);
    }

    fn find(&self, adapter_id: LUID, name: &str) -> Option<DxgiInfo> {
        let factory = self.0.as_ref()?;
        // SAFETY: LUID is copied from the target path and DXGI returns an
        // owned adapter interface for the duration of output enumeration.
        let adapter = unsafe { factory.EnumAdapterByLuid::<IDXGIAdapter>(adapter_id) }.ok()?;
        for i in 0..4096 {
            // SAFETY: adapter remains alive and each output reference is
            // released by the windows-rs wrapper at the end of the iteration.
            let output = unsafe { adapter.EnumOutputs(i) }.ok()?;
            let advanced = output.cast::<IDXGIOutput6>().ok().and_then(|o| {
                // SAFETY: o is an owned IDXGIOutput6, GetDesc1 copies the descriptor.
                unsafe { o.GetDesc1() }.ok()
            });
            let (device, attached, hdr_active) = if let Some(desc) = advanced {
                (
                    desc.DeviceName,
                    desc.AttachedToDesktop,
                    Some(desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020),
                )
            } else {
                // SAFETY: output is a live IDXGIOutput, GetDesc copies the descriptor.
                let Ok(desc) = (unsafe { output.GetDesc() }) else {
                    continue;
                };
                (desc.DeviceName, desc.AttachedToDesktop, None)
            };
            if !attached.as_bool() || !text(&device).is_some_and(|s| s.eq_ignore_ascii_case(name)) {
                continue;
            }
            let mpo = output.cast::<IDXGIOutput2>().ok().map(|o| {
                // SAFETY: successful QueryInterface guarantees IDXGIOutput2.
                unsafe { o.SupportsOverlays() }.as_bool()
            });
            return Some(DxgiInfo { mpo, hdr_active });
        }
        None
    }
}

// Win11 SDK 10.0.26100 wingdi.h DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO_2.
// windows-rs 0.101 only projects the older command. Unlike the original,
// this query distinguishes a wide-gamut SDR desktop from active HDR.
#[repr(C)]
#[derive(Default)]
struct AdvancedColor2 {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    flags: u32,
    encoding: u32,
    bits_per_channel: u32,
    active_mode: u32,
}

impl AdvancedColor2 {
    fn hdr(&self) -> (Option<bool>, Option<bool>) {
        let enabled = match self.active_mode {
            0 | 1 => Some(false), // SDR or wide color gamut.
            2 => Some(true),
            _ => None,
        };
        (Some(self.flags & (1 << 4) != 0), enabled)
    }
}

fn hdr(
    target: DISPLAYCONFIG_PATH_TARGET_INFO,
    dxgi_active: Option<bool>,
) -> (Option<bool>, Option<bool>) {
    let mut info = AdvancedColor2 {
        header: header::<AdvancedColor2>(
            DISPLAYCONFIG_DEVICE_INFO_TYPE(15),
            target.adapterId,
            target.id,
        ),
        ..Default::default()
    };
    // SAFETY: C layout, full packet pointer and size for device query 15.
    if unsafe { DisplayConfigGetDeviceInfo((&raw mut info).cast()) } == 0 {
        return info.hdr();
    }
    let mut legacy = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
        header: header::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>(
            DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
            target.adapterId,
            target.id,
        ),
        ..Default::default()
    };
    // SAFETY: writable packet with the exact type and size for this query.
    if unsafe { DisplayConfigGetDeviceInfo((&raw mut legacy).cast()) } == 0 {
        // SAFETY: the documented value member spans all 32 initialized flag bits.
        let flags = unsafe { legacy.Anonymous.value };
        return (Some(flags & 1 != 0), dxgi_active.or(Some(flags & 2 != 0)));
    }
    // An SDR color space alone says nothing about *support* for HDR.
    (dxgi_active.filter(|&active| active), dxgi_active)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_color_and_user_preference_are_not_active_hdr() {
        let mut info = AdvancedColor2 {
            flags: 0x43,
            active_mode: 1,
            ..Default::default()
        };
        assert_eq!(info.hdr(), (Some(false), Some(false)));
        info.flags = 0x31;
        info.active_mode = 0;
        assert_eq!(info.hdr(), (Some(true), Some(false)));
        info.active_mode = 2;
        assert_eq!(info.hdr(), (Some(true), Some(true)));
    }
}
