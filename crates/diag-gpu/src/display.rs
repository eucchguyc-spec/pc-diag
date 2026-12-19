//! Each active path is an output. A clone group can have one GDI source
//! but multiple physical targets with independent names and timings.
mod capabilities;
mod edid;
#[cfg(test)]
mod tests;

use diag_model::{DiagnosticTag, DisplayOutputReport, GpuAdapterReport, GpuAndDisplayReport};
use windows::{
    Win32::{
        Devices::Display::*,
        Foundation::{
            ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_DATA, ERROR_SUCCESS, LUID, WIN32_ERROR,
        },
        Graphics::Gdi::{
            DEVMODEW, DM_POSITION, ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_MODE,
            EnumDisplaySettingsExW,
        },
    },
    core::HSTRING,
};

pub(crate) fn collect(report: &mut GpuAndDisplayReport) {
    report.mpo_registry_disabled = capabilities::mpo_disabled(&mut report.warnings);
    report.displays_complete = Some(false);
    let topology = match active_paths() {
        Ok(t) => t,
        Err(code) => {
            report
                .warnings
                .push(format!("QueryDisplayConfig={}", code.0));
            return;
        }
    };
    report.displays_complete = Some(true);
    let outputs = capabilities::Outputs::open();
    for path in &topology.paths {
        let unique = topology
            .paths
            .iter()
            .filter(|p| {
                p.sourceInfo.adapterId == path.sourceInfo.adapterId
                    && p.sourceInfo.id == path.sourceInfo.id
            })
            .take(2)
            .count()
            == 1;
        let mut display = describe(path, &topology.modes, unique, &mut report.warnings);
        if display.display_name.is_empty()
            || display.width == 0
            || display.height == 0
            || display.current_refresh_hz == 0.0
        {
            report.displays_complete = Some(false);
        }
        outputs.query(&mut display, path.targetInfo, unique);
        display.vrr.edid = display.monitor_device_path.as_deref().and_then(edid::vrr);
        if display.vrr.edid == Some(true) {
            display.vrr_supported = Some(true);
            display.vrr.source = Some("Edid".into());
        }
        classify(&mut display, &report.adapters);
        report.displays.push(display);
    }
}

#[derive(Default)]
struct Topology {
    paths: Vec<DISPLAYCONFIG_PATH_INFO>,
    modes: Vec<DISPLAYCONFIG_MODE_INFO>,
}

fn active_paths() -> Result<Topology, WIN32_ERROR> {
    let flags = QDC_ONLY_ACTIVE_PATHS;
    // The desktop may change between the count and data calls.
    for _ in 0..4 {
        let (mut paths, mut modes) = (0, 0);
        // SAFETY: both lengths are separate, writable DWORDs.
        let result = unsafe { GetDisplayConfigBufferSizes(flags, &mut paths, &mut modes) };
        if result != ERROR_SUCCESS {
            return Err(result);
        }
        if paths == 0 {
            return Ok(Topology::default());
        }
        if paths > 4096 || modes > 16384 {
            return Err(ERROR_INVALID_DATA);
        }
        let mut topology = Topology {
            paths: vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize],
            modes: vec![DISPLAYCONFIG_MODE_INFO::default(); modes.max(1) as usize],
        };
        // SAFETY: each vector is initialized for at least the count passed.
        // QDC_ONLY_ACTIVE_PATHS requires a null final pointer.
        let result = unsafe {
            QueryDisplayConfig(
                flags,
                &mut paths,
                topology.paths.as_mut_ptr(),
                &mut modes,
                topology.modes.as_mut_ptr(),
                None,
            )
        };
        if result == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        if result != ERROR_SUCCESS {
            return Err(result);
        }
        if paths as usize > topology.paths.len() || modes as usize > topology.modes.len() {
            return Err(ERROR_INVALID_DATA);
        }
        topology.paths.truncate(paths as usize);
        topology.modes.truncate(modes as usize);
        return Ok(topology);
    }
    Err(ERROR_INSUFFICIENT_BUFFER)
}

fn header<T>(
    kind: DISPLAYCONFIG_DEVICE_INFO_TYPE,
    adapter: LUID,
    id: u32,
) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: kind,
        size: size_of::<T>() as u32,
        adapterId: adapter,
        id,
    }
}

fn text(buffer: &[u16]) -> Option<String> {
    let len = buffer
        .iter()
        .position(|&ch| ch == 0)
        .unwrap_or(buffer.len());
    let value = String::from_utf16_lossy(&buffer[..len]).trim().to_owned();
    (!value.is_empty()).then_some(value)
}

fn names(
    path: &DISPLAYCONFIG_PATH_INFO,
    display: &mut DisplayOutputReport,
    warnings: &mut Vec<String>,
) {
    let (source, target) = (path.sourceInfo, path.targetInfo);
    let mut s = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: header::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(
            DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            source.adapterId,
            source.id,
        ),
        ..Default::default()
    };
    // SAFETY: the C packet starts with the matching header and advertises
    // the size of the whole live packet, including its UTF-16 output array.
    let result = unsafe { DisplayConfigGetDeviceInfo((&raw mut s).cast()) };
    if result == 0 {
        display.display_name = text(&s.viewGdiDeviceName).unwrap_or_default();
    } else {
        warnings.push(format!("DisplayConfigSource[{}]={result}", source.id));
    }
    let mut t = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: header::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(
            DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            target.adapterId,
            target.id,
        ),
        ..Default::default()
    };
    // SAFETY: matching target packet and size, writable until return.
    let result = unsafe { DisplayConfigGetDeviceInfo((&raw mut t).cast()) };
    if result == 0 {
        display.monitor_name = text(&t.monitorFriendlyDeviceName);
        display.monitor_device_path = text(&t.monitorDevicePath);
    } else {
        warnings.push(format!("DisplayConfigTarget[{}]={result}", target.id));
    }
}

fn source_mode(
    source: DISPLAYCONFIG_PATH_SOURCE_INFO,
    modes: &[DISPLAYCONFIG_MODE_INFO],
) -> Option<DISPLAYCONFIG_SOURCE_MODE> {
    // SAFETY: without QDC_VIRTUAL_MODE_AWARE the full DWORD is modeInfoIdx.
    let index = unsafe { source.Anonymous.modeInfoIdx };
    let mode = modes.get(index as usize)?;
    if mode.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE
        || mode.adapterId != source.adapterId
        || mode.id != source.id
    {
        return None;
    }
    // SAFETY: the tag and both source identifiers match this union variant.
    let mode = unsafe { mode.Anonymous.sourceMode };
    (mode.width > 0 && mode.height > 0).then_some(mode)
}

fn hz(rate: DISPLAYCONFIG_RATIONAL) -> Option<f64> {
    (rate.Numerator != 0 && rate.Denominator != 0)
        .then(|| f64::from(rate.Numerator) / f64::from(rate.Denominator))
}

fn refresh_rate(
    target: DISPLAYCONFIG_PATH_TARGET_INFO,
    modes: &[DISPLAYCONFIG_MODE_INFO],
) -> Option<f64> {
    if let Some(hz) = hz(target.refreshRate) {
        return Some(hz);
    }
    // SAFETY: same non-virtual query as in source_mode.
    let index = unsafe { target.Anonymous.modeInfoIdx };
    let mode = modes.get(index as usize)?;
    if mode.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_TARGET
        || mode.adapterId != target.adapterId
        || mode.id != target.id
    {
        return None;
    }
    // SAFETY: the type tag selects a target mode.
    hz(unsafe { mode.Anonymous.targetMode.targetVideoSignalInfo.vSyncFreq })
}

fn settings(name: &HSTRING, index: ENUM_DISPLAY_SETTINGS_MODE) -> Option<DEVMODEW> {
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: name is NUL terminated, dmSize matches the writable buffer and
    // dmDriverExtra is zero. Default flags exclude unsupported raw modes.
    unsafe { EnumDisplaySettingsExW(name, index, &mut mode, Default::default()) }
        .as_bool()
        .then_some(mode)
}

fn highest_hz(
    modes: impl Iterator<Item = DEVMODEW>,
    width: u32,
    height: u32,
    rotated: bool,
) -> Option<f64> {
    let (mut exact, mut native) = (None, None);
    for mode in modes {
        let hz = mode.dmDisplayFrequency;
        if hz <= 1 {
            continue;
        } // 0 and 1 are default timing sentinels.
        if mode.dmPelsWidth == width && mode.dmPelsHeight == height {
            exact = exact.max(Some(hz));
        } else if rotated && mode.dmPelsWidth == height && mode.dmPelsHeight == width {
            native = native.max(Some(hz));
        }
    }
    // Some drivers only list pre-rotation dimensions. Never mix these with
    // an exact desktop match when both orientations have their own rates.
    exact.or(native).map(f64::from)
}

fn output_rates(
    target_hz: Option<f64>,
    unique_source: bool,
    source_hz: Option<u32>,
    source_max: impl FnOnce() -> Option<f64>,
) -> (f64, Option<f64>) {
    // Clone targets share one desktop, but not necessarily a scan-out
    // frequency. Never attribute a shared GDI mode list to either panel.
    if !unique_source {
        return (target_hz.unwrap_or_default(), None);
    }
    (
        target_hz
            .or_else(|| source_hz.filter(|&hz| hz > 1).map(f64::from))
            .unwrap_or_default(),
        source_max(),
    )
}

fn describe(
    path: &DISPLAYCONFIG_PATH_INFO,
    modes: &[DISPLAYCONFIG_MODE_INFO],
    unique_source: bool,
    warnings: &mut Vec<String>,
) -> DisplayOutputReport {
    let mut display = DisplayOutputReport {
        adapter_luid: crate::luid(path.targetInfo.adapterId),
        ..Default::default()
    };
    names(path, &mut display, warnings);
    let name = HSTRING::from(display.display_name.as_str());
    let current = (!name.is_empty())
        .then(|| settings(&name, ENUM_CURRENT_SETTINGS))
        .flatten();
    if let Some(source) = source_mode(path.sourceInfo, modes) {
        display.width = source.width;
        display.height = source.height;
        display.is_primary = source.position.x == 0 && source.position.y == 0;
    } else if let Some(mode) = current
        && mode.dmFields.contains(DM_POSITION)
    {
        // SAFETY: EnumDisplaySettingsExW returned a display DEVMODE
        // with the DM_POSITION flag, selecting the display member.
        let position = unsafe { mode.Anonymous1.Anonymous2.dmPosition };
        display.is_primary = position.x == 0 && position.y == 0;
    }
    // A path can expose pre-rotation dimensions. GDI's current desktop
    // coordinates are the ones to compare with the GDI mode list.
    let rotated = matches!(
        path.targetInfo.rotation,
        DISPLAYCONFIG_ROTATION_ROTATE90 | DISPLAYCONFIG_ROTATION_ROTATE270
    );
    if let Some(mode) = current
        && mode.dmPelsWidth != 0
        && mode.dmPelsHeight != 0
    {
        display.width = mode.dmPelsWidth;
        display.height = mode.dmPelsHeight;
    }
    (
        display.current_refresh_hz,
        display.max_refresh_hz_at_current_res,
    ) = output_rates(
        refresh_rate(path.targetInfo, modes),
        unique_source,
        current.map(|m| m.dmDisplayFrequency),
        || {
            if name.is_empty() || display.width == 0 || display.height == 0 {
                return None;
            }
            let modes = (0..65536).map_while(|i| settings(&name, ENUM_DISPLAY_SETTINGS_MODE(i)));
            highest_hz(modes, display.width, display.height, rotated)
        },
    );
    if display.width == 0 || display.height == 0 || display.current_refresh_hz == 0.0 {
        warnings.push(format!("DisplayMode[{}]=Unavailable", path.targetInfo.id));
    }
    display
}

fn classify(display: &mut DisplayOutputReport, adapters: &[GpuAdapterReport]) {
    if let Some(adapter) = adapters.iter().find(|a| {
        !a.is_software
            && !display.adapter_luid.is_empty()
            && (a.luid == display.adapter_luid || a.alias_luids.contains(&display.adapter_luid))
    }) {
        display.adapter_name.clone_from(&adapter.name);
        display.adapter_is_discrete = adapter.is_discrete;
        if display.is_primary
            && !adapter.is_discrete
            && adapters.iter().any(|a| a.is_discrete && !a.is_software)
        {
            display.tags.push(DiagnosticTag::OutputOnIgpu);
        }
    }
    if display.current_refresh_hz > 0.0
        && display
            .max_refresh_hz_at_current_res
            .is_some_and(|max| max - display.current_refresh_hz >= 5.0)
    {
        display.tags.push(DiagnosticTag::RefreshRateMismatch);
    }
}
