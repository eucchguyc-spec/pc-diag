//! Synchronous C ABI from PawnIOLib/include/PawnIOLib.h. One executor per
//! verified module. No caller-controlled file, function name or control ABI.
use super::{super::trust::Assets, Connection};
use libloading::{
    Library,
    os::windows::{
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library as WinLibrary,
    },
};
use std::{
    collections::BTreeMap,
    ffi::{c_char, c_void},
    ptr::{self, NonNull},
};

type Open = unsafe extern "system" fn(*mut *mut c_void) -> i32;
type Load = unsafe extern "system" fn(*mut c_void, *const u8, usize) -> i32;
type Execute = unsafe extern "system" fn(
    *mut c_void,
    *const c_char,
    *const u64,
    usize,
    *mut u64,
    usize,
    *mut usize,
) -> i32;
type Close = unsafe extern "system" fn(*mut c_void) -> i32;
type Executor = NonNull<c_void>;

fn hr(op: &str, code: i32) -> Result<(), String> {
    if code < 0 {
        Err(format!("PawnIO:{op}:0x{code:08X}"))
    } else {
        Ok(())
    }
}

struct PawnioLibrary {
    open: Open,
    load: Load,
    execute: Execute,
    close: Close,
    library: Library,
}

impl PawnioLibrary {
    fn bind(assets: &Assets) -> Result<Self, String> {
        let path = assets.dll_path();
        if !path.is_absolute() {
            return Err("PawnIO:DllPath".into());
        }
        // Assets pins the verified official executable image at its
        // absolute path. Only the protected system install may supply sibling
        // dependencies. A writable portable directory never joins the search.
        let flags = if assets.is_system_dll() {
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32
        } else {
            LOAD_LIBRARY_SEARCH_SYSTEM32
        };
        // SAFETY: load_with_flags calls LoadLibraryExW with the pinned path.
        let library: Library = unsafe { WinLibrary::load_with_flags(path, flags) }
            .map_err(|_| "PawnIO:LoadLibrary")?
            .into();
        // SAFETY: WINAPI signatures as declared in the official header.
        // Function pointers are private and retained with the loaded module.
        let (open, load, execute, close) = unsafe {
            (
                *library
                    .get::<Open>(b"pawnio_open\0")
                    .map_err(|_| "PawnIO:MissingOpen")?,
                *library
                    .get::<Load>(b"pawnio_load\0")
                    .map_err(|_| "PawnIO:MissingLoad")?,
                *library
                    .get::<Execute>(b"pawnio_execute\0")
                    .map_err(|_| "PawnIO:MissingExecute")?,
                *library
                    .get::<Close>(b"pawnio_close\0")
                    .map_err(|_| "PawnIO:MissingClose")?,
            )
        };
        Ok(Self {
            open,
            load,
            execute,
            close,
            library,
        })
    }

    fn open(&self) -> Result<Executor, String> {
        let mut raw = ptr::null_mut();
        // SAFETY: initialized out pointer to one HANDLE. Validate before use.
        hr("Open", unsafe { (self.open)(&mut raw) })?;
        NonNull::new(raw)
            .filter(|p| p.as_ptr().addr() != usize::MAX)
            .ok_or_else(|| "PawnIO:InvalidHandle".into())
    }

    fn close(&self, handle: Executor) -> Result<(), String> {
        // SAFETY: unique executor removed from the live set or a failed load.
        hr("Close", unsafe { (self.close)(handle.as_ptr()) })
    }
}

// Keep the FFI allowlist narrower than the official modules. The LPC decoder
// needs private index, bank and chip-selection transactions to read monitors.
fn permitted(file: &str, name: &str, input: &[i64], out: usize) -> bool {
    if file == "LpcIO.bin" {
        // Only selectors and status bytes within a monitor BAR are needed.
        // The signed module separately validates the discovered BAR list.
        return match (name, input, out) {
            ("ioctl_select_slot", [0 | 1], 0)
            | ("ioctl_find_bars", [], 0)
            | ("ioctl_superio_inb", [7 | 0x30], 1)
            | ("ioctl_superio_inw", [0x20 | 0x60], 1)
            | ("ioctl_superio_outb", [7, 0..=0xff] | [2, 2], 0)
            | ("ioctl_pio_outb", [0x2e | 0x4e, 1 | 0x55 | 0x87 | 0xaa], 0) => true,
            ("ioctl_pio_inb", [port @ 0x100..=0xfff], 1) => matches!(port & 7, 4..=6),
            ("ioctl_pio_outb", [port @ 0x100..=0xfff, value @ 0..=0xff], 0) => {
                matches!(port & 7, 5 | 6) || (port & 7 == 4 && matches!(value, 1 | 0xff))
            }
            _ => false,
        };
    }
    matches!(
        (file, name, input, out),
        (
            "IntelMSR.bin",
            "ioctl_read_msr",
            [0x198 | 0x19c | 0x1a2 | 0x1b1 | 0x606 | 0x611],
            1
        ) | (
            "AMDFamily17.bin",
            "ioctl_read_msr",
            [0xc001_0299 | 0xc001_029b],
            1
        ) | (
            "AMDFamily17.bin",
            "ioctl_read_smn",
            [0x59800 | 0x5a008 | 0x5a00c | 0x5a010 | 0x5a014],
            1
        ) | ("RyzenSMU.bin", "ioctl_resolve_pm_table", [], 2)
            | ("RyzenSMU.bin", "ioctl_update_pm_table", [], 0)
            | ("RyzenSMU.bin", "ioctl_read_pm_table", [], 1..=512)
            | (
                "SmbusI801.bin" | "SmbusPIIX4.bin",
                "ioctl_smbus_xfer",
                [0x18..=0x1f, 1, 5..=7, 3]
                    | [0x50..=0x57, 1, 0 | 3 | 0x31, 3]
                    | [0x50..=0x57, 1, 0..=2 | 5 | 14 | 0x1a, 2],
                1
            )
    )
}

pub(in crate::kernel_sensors) struct Modules {
    initial: Option<Executor>,
    loaded: BTreeMap<&'static str, Executor>,
    rejected: BTreeMap<&'static str, String>,
    close_error: Option<String>,
    bank_port: Option<i64>,
    lib: Option<PawnioLibrary>,
    assets: Assets,
}

impl Modules {
    pub(super) fn prepare(assets: Assets) -> Result<Self, String> {
        Ok(Self {
            initial: None,
            loaded: BTreeMap::new(),
            rejected: BTreeMap::new(),
            close_error: None,
            bank_port: None,
            lib: Some(PawnioLibrary::bind(&assets)?),
            assets,
        })
    }

    pub(super) fn load_failure(&self) -> Option<String> {
        if let Some(reason) = &self.close_error {
            return Some(reason.clone());
        }
        if !self.loaded.is_empty() {
            return None;
        }
        self.rejected.values().next().cloned()
    }

    fn executor(&mut self, module: &'static str) -> Option<Executor> {
        if let Some(existing) = self.loaded.get(module) {
            return Some(*existing);
        }
        // Loading can access hardware. Keep this lazy, inside the same bus
        // lock(s) as the decoder's first transaction with the module.
        let bytes = self.assets.module(module)?;
        if bytes.is_empty() || bytes.len() > u32::MAX as usize {
            return None;
        }
        if self.rejected.contains_key(module) {
            return None;
        }
        let lib = self.lib.as_ref()?;
        let handle = match self.initial.take().map_or_else(|| lib.open(), Ok) {
            Ok(handle) => handle,
            Err(error) => {
                self.rejected.insert(module, error);
                return None;
            }
        };
        // SAFETY: fresh validated handle and exact byte length of a pinned
        // reviewed module. The official driver must accept the module's own
        // signature. The library consumes the byte slice synchronously.
        let code = unsafe { (lib.load)(handle.as_ptr(), bytes.as_ptr(), bytes.len()) };
        if code < 0 {
            if let Err(e) = lib.close(handle) {
                self.close_error = Some(e);
            }
            self.rejected
                .insert(module, format!("PawnIO:Module:{module}:0x{code:08X}"));
            return None;
        }
        self.loaded.insert(module, handle);
        Some(handle)
    }

    pub(in crate::kernel_sensors) fn execute(
        &mut self,
        file: &'static str,
        name: &'static str,
        input: &[i64],
        output: &mut [i64],
    ) -> Option<usize> {
        let bank = self.bank_port.take();
        if self.close_error.is_some()
            || !permitted(file, name, input, output.len())
            || !super::locks::holds_required_locks(file, name)
        {
            return None;
        }
        if name == "ioctl_pio_outb"
            && let [port, _] = input
            && *port >= 0x100
            && (port & 7) == 6
            && Some(*port) != bank
        {
            // Never send monitor data. The only write to its data port
            // selects/restores bank 4Eh immediately after choosing index 4Eh.
            return None;
        }
        let mut function = [0u8; 32];
        if name.len() >= function.len() {
            return None;
        }
        function[..name.len()].copy_from_slice(name.as_bytes());
        let handle = self.executor(file)?;
        let lib = self.lib.as_ref()?;
        let mut written = 0;
        let read = if input.is_empty() {
            ptr::null()
        } else {
            input.as_ptr().cast()
        };
        let write = if output.is_empty() {
            ptr::null_mut()
        } else {
            output.as_mut_ptr().cast()
        };
        // SAFETY: synchronous call on this module's executor. The function
        // name is terminated. Counts are 64-bit cells, not bytes. Both signed
        // and unsigned views have identical alignment and accept every bit
        // pattern. Disjoint buffers remain live until this call returns.
        let status = unsafe {
            (lib.execute)(
                handle.as_ptr(),
                function.as_ptr().cast(),
                read,
                input.len(),
                write,
                output.len(),
                &mut written,
            )
        };
        if status < 0 || written != output.len() {
            return None;
        }
        if name == "ioctl_pio_outb"
            && let [port, 0x4e] = input
            && *port >= 0x100
            && port & 7 == 5
        {
            self.bank_port = Some(port + 1);
        }
        Some(written)
    }
}

impl Connection for Modules {
    fn connect(&mut self) -> Result<(), String> {
        // Verify the device can actually be opened before reporting Active.
        let lib = self.lib.as_ref().ok_or("PawnIO:ConnectionClosed")?;
        self.initial = Some(lib.open()?);
        Ok(())
    }

    fn disconnect(&mut self) -> Result<(), String> {
        let Some(lib) = self.lib.take() else {
            return Ok(());
        };
        let mut result = self.close_error.take().map_or(Ok(()), Err);
        for handle in self
            .initial
            .take()
            .into_iter()
            .chain(std::mem::take(&mut self.loaded).into_values())
        {
            // Attempt every close even if a previous handle failed.
            result = result.and(lib.close(handle));
        }
        // Explicit close exposes FreeLibrary errors to the update gate.
        // No callable function pointers remain after this handoff. Assets
        // stay pinned until the owner finishes stopping its own service.
        let unload = lib
            .library
            .close()
            .map_err(|_| "PawnIO:FreeLibrary".to_owned());
        result.and(unload)
    }
}

impl Drop for Modules {
    fn drop(&mut self) {
        let _ = self.disconnect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ddr4_spd_evidence_is_limited_to_fixed_byte_reads() {
        for module in ["SmbusI801.bin", "SmbusPIIX4.bin"] {
            for register in [0, 1, 2, 14] {
                let allowed = |addr, direction, protocol, size| {
                    permitted(
                        module,
                        "ioctl_smbus_xfer",
                        &[addr, direction, register, protocol],
                        size,
                    )
                };
                assert!(allowed(0x50, 1, 2, 1));
                assert!(allowed(0x57, 1, 2, 1));
                assert!(!allowed(0x50, 0, 2, 1));
                // Offset 0 already supports the read-only, two-byte
                // DDR5 hub identifier. The DDR4 fallback adds no word reads.
                assert_eq!(allowed(0x50, 1, 3, 1), register == 0);
                assert!(!allowed(0x50, 0, 3, 1));
                assert!(!allowed(0x50, 1, 2, 2));
                assert!(!allowed(0x58, 1, 2, 1));
                assert!(!allowed(0x36, 1, 2, 1));
            }
        }
    }

    #[test]
    fn ffi_rejects_unknown_and_wrong_sized_calls() {
        assert!(permitted("LpcIO.bin", "ioctl_superio_outb", &[7, 11], 0));
        assert!(permitted("LpcIO.bin", "ioctl_pio_outb", &[0x295, 0x4e], 0));
        assert!(!permitted("LpcIO.bin", "ioctl_pio_outb", &[0x294, 0x70], 0));
        assert!(!permitted("LpcIO.bin", "ioctl_superio_outb", &[0x30, 1], 0));
        assert!(!permitted("LpcIO.bin", "ioctl_pio_outb", &[0x3f8, 0], 0));
        assert!(permitted("IntelMSR.bin", "ioctl_read_msr", &[0x19c], 1));
        assert!(permitted("IntelMSR.bin", "ioctl_read_msr", &[0x198], 1));
        assert!(!permitted(
            "IntelMSR.bin",
            "ioctl_write_msr",
            &[0x198, 55],
            0
        ));
        assert!(!permitted("IntelMSR.bin", "ioctl_read_msr", &[0x19c], 2));
        assert!(!permitted(
            "IntelMSR.bin",
            "ioctl_write_msr",
            &[0x19c, 1],
            0
        ));
        assert!(!permitted("Other.bin", "ioctl_read_msr", &[0x19c], 1));
        assert!(!permitted("RyzenSMU.bin", "ioctl_read_pm_table", &[], 513));
        assert!(!permitted(
            "SmbusI801.bin",
            "ioctl_smbus_xfer",
            &[0x18, 0, 5, 3],
            1
        ));
        assert!(!permitted(
            "SmbusPIIX4.bin",
            "ioctl_smbus_xfer",
            &[0, 1, 5, 3],
            1
        ));
    }
}
