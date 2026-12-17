//! The user-mode GDI32 KMT queries report the actual WDDM version and
//! adapter PCI address. CheckInterfaceSupport returns a UMD file version,
//! which cannot reliably distinguish WDDM revisions.
use super::{library, pci::Address};
mod perf;
pub(super) use perf::Performance;
use std::ffi::c_void;
use windows::{
    Wdk::Graphics::Direct3D::*,
    Win32::{
        Foundation::LUID,
        Graphics::DXCore::{IDXCoreAdapter, IDXCoreAdapterFactory, IsIntegrated},
    },
    core::{GUID, HRESULT, Interface},
};

#[derive(Default)]
pub(super) struct Driver {
    pub address: Option<Address>,
    pub instance_id: Option<String>,
    pub indirect: bool,
    pub wddm: Option<String>,
    pub integrated: Option<bool>,
}

pub(super) fn query(luid: LUID) -> Driver {
    let integrated = dxcore_integrated(luid);
    let mut open = D3DKMT_OPENADAPTERFROMLUID {
        AdapterLuid: luid,
        hAdapter: 0,
    };
    // SAFETY: adapter LUID came from GetDesc1, and open is writable.
    if unsafe { D3DKMTOpenAdapterFromLuid(&mut open) }.is_err() {
        return Driver {
            integrated,
            ..Default::default()
        };
    }
    let handle = Handle(open.hAdapter);
    // SAFETY: each KMTQAITYPE below uses the exact corresponding fixed-size
    // output structure from d3dkmthk.h. None has input or nested pointers.
    let (address, version, kind) = unsafe {
        (
            handle.read::<D3DKMT_ADAPTERADDRESS>(KMTQAITYPE_ADAPTERADDRESS),
            handle.read::<D3DKMT_DRIVERVERSION>(KMTQAITYPE_DRIVERVERSION),
            handle.read::<D3DKMT_ADAPTERTYPE>(KMTQAITYPE_ADAPTERTYPE),
        )
    };
    // SAFETY: the union is a single initialized UINT. Bits 4, 5 and 6
    // are HybridDiscrete, HybridIntegrated and IndirectDisplayDevice.
    let flags = kind.map(|kind| unsafe { kind.Anonymous.Value });
    let integrated = integrated.or_else(|| match flags? & 0x30 {
        0x10 => Some(false),
        0x20 => Some(true),
        _ => None,
    });
    Driver {
        address: address.and_then(|a| Address::new(a.BusNumber, a.DeviceNumber, a.FunctionNumber)),
        instance_id: handle.instance_id(),
        indirect: flags.is_some_and(|f| f & 0x40 != 0),
        wddm: version
            .filter(|v| v.0 >= 1000)
            .map(|v| format!("{}.{}", v.0 / 1000, v.0 % 1000 / 100)),
        integrated,
    }
}

struct Handle(u32);

// The hardware key ends in Enum\<enumerator>\<device>\<instance>\Device
// Parameters. The preceding control-set number varies across machines.
fn instance_from_key(key: &str) -> Option<String> {
    let mut parts = key.rsplit('\\');
    if !parts.next()?.eq_ignore_ascii_case("Device Parameters") {
        return None;
    }
    let instance = parts.next()?;
    let device = parts.next()?;
    let enumerator = parts.next()?;
    if !parts.next()?.eq_ignore_ascii_case("Enum") || [enumerator, device, instance].contains(&"") {
        return None;
    }
    Some(format!(r"{enumerator}\{device}\{instance}"))
}

impl Handle {
    fn instance_id(&self) -> Option<String> {
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let mut value = D3DKMT_QUERY_PHYSICAL_ADAPTER_PNP_KEY {
            PhysicalAdapterIndex: 0,
            PnPKeyType: D3DKMT_PNP_KEY_HARDWARE,
            pDest: windows::core::PWSTR(buf.as_mut_ptr()),
            pCchDest: &mut size,
        };
        let mut query = D3DKMT_QUERYADAPTERINFO {
            hAdapter: self.0,
            Type: KMTQAITYPE_PHYSICALADAPTERPNPKEY,
            pPrivateDriverData: (&raw mut value).cast(),
            PrivateDriverDataSize: size_of_val(&value) as u32,
        };
        // SAFETY: this exact KMT query takes a PnP descriptor with a live
        // WCHAR buffer whose capacity in characters is supplied by size.
        unsafe { D3DKMTQueryAdapterInfo(&mut query) }.ok().ok()?;
        let key = String::from_utf16(buf.get(..size as usize)?.strip_suffix(&[0])?).ok()?;
        instance_from_key(&key)
    }

    /// # Safety
    /// T must be the exact plain-data output for this KMT query, with
    /// every output bit pattern valid. Any input fields must accept zero.
    unsafe fn read<T: Default>(&self, kind: KMTQUERYADAPTERINFOTYPE) -> Option<T> {
        let mut out = T::default();
        let mut query = D3DKMT_QUERYADAPTERINFO {
            hAdapter: self.0,
            Type: kind,
            pPrivateDriverData: (&raw mut out).cast(),
            PrivateDriverDataSize: size_of::<T>() as u32,
        };
        // SAFETY: caller pairs kind and T. The live handle and aligned output
        // remain valid throughout this synchronous call.
        unsafe { D3DKMTQueryAdapterInfo(&mut query) }
            .is_ok()
            .then_some(out)
    }
}

#[test]
fn hardware_key_identifies_an_exact_instance() {
    assert_eq!(instance_from_key(r"\REGISTRY\MACHINE\SYSTEM\ControlSet007\Enum\PCI\VEN_1234&DEV_5678\4&012&2\Device Parameters").as_deref(), Some(r"PCI\VEN_1234&DEV_5678\4&012&2"));
    assert_eq!(
        instance_from_key(r"Enum\PCI\DEVICE\Device Parameters"),
        None
    );
    assert_eq!(instance_from_key(r"\Control\Class\{guid}\0000"), None);
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: exactly one close for this successful OpenAdapterFromLuid.
        let _ = unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: self.0 }) };
    }
}

// Load DXCore only when available so older Windows installations can
// still start. This property distinguishes Intel discrete GPUs and APUs
// with a large reserved framebuffer without creating a D3D device.
fn dxcore_integrated(luid: LUID) -> Option<bool> {
    type Create = unsafe extern "system" fn(*const GUID, *mut *mut c_void) -> HRESULT;
    let dll = library::system("dxcore.dll")?;
    let mut ptr = std::ptr::null_mut();
    // SAFETY: DXCoreCreateAdapterFactory has this ABI in dxcore.h. Its
    // interface out-parameter is initialized, writable and locally owned.
    unsafe {
        let create = dll.get::<Create>(b"DXCoreCreateAdapterFactory\0").ok()?;
        create(&IDXCoreAdapterFactory::IID, &mut ptr).ok().ok()?;
    }
    if ptr.is_null() {
        return None;
    }
    // SAFETY: the requested factory IID owns one COM reference on success.
    // Adapter and factory drop before the library, even on early returns.
    let factory = unsafe { IDXCoreAdapterFactory::from_raw(ptr) };
    // SAFETY: the LUID lives through the call. windows-rs provides the IID.
    let adapter = unsafe { factory.GetAdapterByLuid::<IDXCoreAdapter>(&luid) }.ok()?;
    let mut value = 0u8;
    // SAFETY: IsIntegrated is a single C++ bool. Reading a byte first
    // permits rejecting invalid values without constructing a Rust bool.
    unsafe { adapter.GetProperty(IsIntegrated, 1, (&raw mut value).cast()) }.ok()?;
    match value {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}
