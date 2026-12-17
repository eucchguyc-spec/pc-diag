//! ntdll.dll user-mode imports. The WDK namespace contains the generated
//! bindings for RtlGetVersion and NtQuerySystemInformation in windows-rs.
use super::{Os, Probe};
use std::mem::{offset_of, size_of};
use windows::{
    Wdk::System::{
        SystemInformation::{
            NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS, SystemCodeIntegrityInformation,
        },
        SystemServices::RtlGetVersion,
    },
    Win32::{
        Foundation::{
            NTSTATUS, STATUS_INVALID_INFO_CLASS, STATUS_NOT_IMPLEMENTED, STATUS_NOT_SUPPORTED,
        },
        System::{
            SystemInformation::{
                GetNativeSystemInfo, OSVERSIONINFOEXW, OSVERSIONINFOW,
                PROCESSOR_ARCHITECTURE_AMD64, PROCESSOR_ARCHITECTURE_ARM,
                PROCESSOR_ARCHITECTURE_ARM64, PROCESSOR_ARCHITECTURE_INTEL, SYSTEM_INFO,
            },
            SystemServices::VER_NT_WORKSTATION,
            WindowsProgramming::SYSTEM_CODEINTEGRITY_INFORMATION,
        },
    },
};

const _: () =
    assert!(offset_of!(OSVERSIONINFOEXW, wServicePackMajor) == size_of::<OSVERSIONINFOW>());
const _: () = assert!(size_of::<SYSTEM_CODEINTEGRITY_INFORMATION>() == 8);
const _: () = assert!(offset_of!(SYSTEM_CODEINTEGRITY_INFORMATION, CodeIntegrityOptions) == 4);

fn ntstatus(status: NTSTATUS) -> Probe<()> {
    match status {
        NTSTATUS(0) => Ok(()),
        STATUS_INVALID_INFO_CLASS | STATUS_NOT_SUPPORTED | STATUS_NOT_IMPLEMENTED => {
            Err("Unsupported".into())
        }
        _ => Err(format!("Unavailable NTSTATUS 0x{:08X}", status.0)),
    }
}

pub(super) fn version() -> Probe<Os> {
    let mut version = OSVERSIONINFOEXW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOEXW>() as u32,
        ..Default::default()
    };
    // SAFETY: RtlGetVersion accepts both forms, distinguished by the
    // leading size. The complete extended structure has the same prefix.
    ntstatus(unsafe { RtlGetVersion((&raw mut version).cast()) })?;
    let mut info = SYSTEM_INFO::default();
    // SAFETY: initialized output of the exact SYSTEM_INFO size.
    unsafe { GetNativeSystemInfo(&mut info) };
    // SAFETY: GetNativeSystemInfo fills the processor architecture pair
    // in the first union. Its first field is an integer newtype.
    let arch = match unsafe { info.Anonymous.Anonymous.wProcessorArchitecture } {
        PROCESSOR_ARCHITECTURE_AMD64 => "x64",
        PROCESSOR_ARCHITECTURE_ARM64 => "ARM64",
        PROCESSOR_ARCHITECTURE_INTEL => "x86",
        PROCESSOR_ARCHITECTURE_ARM => "ARM",
        _ => return Err("Unavailable architecture".into()),
    };
    if version.dwMajorVersion == 0 || version.dwBuildNumber == 0 || version.wProductType == 0 {
        return Err("Unavailable OS version".into());
    }
    Ok(Os {
        major: version.dwMajorVersion,
        build: version.dwBuildNumber,
        workstation: u32::from(version.wProductType) == VER_NT_WORKSTATION,
        arch,
    })
}

fn returned(actual: u32, expected: u32) -> Probe<()> {
    if actual != expected {
        Err(format!("Unavailable length {actual}/{expected}"))
    } else {
        Ok(())
    }
}

pub(super) fn integrity() -> Probe<u32> {
    let size = size_of::<SYSTEM_CODEINTEGRITY_INFORMATION>() as u32;
    let mut ci = SYSTEM_CODEINTEGRITY_INFORMATION {
        Length: size,
        CodeIntegrityOptions: 0,
    };
    let mut count = 0;
    // SAFETY: class 0x67 uses the SDK's two ULONG structure. Length is
    // initialized, the count has independent storage and the call is synchronous.
    ntstatus(unsafe {
        NtQuerySystemInformation(
            SystemCodeIntegrityInformation,
            (&raw mut ci).cast(),
            size,
            &mut count,
        )
    })?;
    returned(count, size)?;
    returned(ci.Length, size)?;
    Ok(ci.CodeIntegrityOptions)
}

fn flag(value: u8) -> Probe<bool> {
    match value {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(format!("Unavailable BOOLEAN 0x{value:02X}")),
    }
}

// These small records are private NT interfaces. An unsupported class,
// changed size or invalid BOOLEAN never implies an observed "Disabled".
pub(super) fn debugger() -> Probe<bool> {
    const CLASS: SYSTEM_INFORMATION_CLASS = SYSTEM_INFORMATION_CLASS(0x23);
    let mut flags = 0u32;
    let mut count = 0;
    // SAFETY: aligned DWORD backing for two BOOLEANs (enabled, not-present).
    // Only two bytes are advertised and read after confirming the return size.
    ntstatus(unsafe { NtQuerySystemInformation(CLASS, (&raw mut flags).cast(), 2, &mut count) })?;
    returned(count, 2)?;
    let [enabled, not_present, ..] = flags.to_ne_bytes();
    flag(not_present)?;
    flag(enabled)
}

pub(super) fn dma() -> Probe<bool> {
    const CLASS: SYSTEM_INFORMATION_CLASS = SYSTEM_INFORMATION_CLASS(202);
    let mut policy = 0u32;
    let mut count = 0;
    // SAFETY: SystemDmaGuardPolicyInformation contains one BOOLEAN.
    // The DWORD provides alignment. No other byte is interpreted.
    ntstatus(unsafe { NtQuerySystemInformation(CLASS, (&raw mut policy).cast(), 1, &mut count) })?;
    returned(count, 1)?;
    flag(policy.to_ne_bytes()[0])
}

#[test]
fn short_or_unsupported_nt_results_leave_flags_unknown() {
    assert!(returned(1, 2).is_err());
    assert!(returned(0, 8).is_err());
    assert!(returned(9, 8).is_err());
    assert!(flag(2).is_err());
    assert_eq!(
        ntstatus(STATUS_INVALID_INFO_CLASS).unwrap_err(),
        "Unsupported"
    );
    assert_eq!(SystemCodeIntegrityInformation.0, 0x67);
}
