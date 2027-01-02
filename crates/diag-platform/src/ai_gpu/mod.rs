//! D3D12 kernels and DMA for the local AI simulator. All native handles
//! belong to an adapter opened by LUID. No implicit/default adapter fallback.
//! A queue submits one list at a time. Buffers rely on D3D12's promotion
//! from COMMON and decay to COMMON at each ExecuteCommandLists boundary.

mod compute;
mod pipeline;
mod queue;
mod transfer;

pub use compute::{Compute, Step, expected_golden};
pub use transfer::Transfer;
use windows::Win32::{
    Foundation::LUID,
    Graphics::{
        Direct3D::D3D_FEATURE_LEVEL_11_0,
        Direct3D12::*,
        Dxgi::{Common::DXGI_SAMPLE_DESC, *},
    },
    System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
};

const MIB: u64 = 1 << 20;
const DISPLAY_RESERVE: u64 = 512 * MIB;

type GpuResult<T> = Result<T, String>;

fn dx(error: windows::core::Error) -> String {
    format!("D3D12 0x{:08X} {}", error.code().0, error.message())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Precision {
    Native,
    Minimum,
    Float,
}

impl Precision {
    fn label(self) -> &'static str {
        match self {
            Self::Native => "Native FP16",
            Self::Minimum => "min16float",
            Self::Float => "FP32",
        }
    }
}

struct Adapter {
    device: ID3D12Device,
    adapter: IDXGIAdapter3,
    capacity: u64,
    uma: bool,
}

pub fn probe_precision(luid: &str) -> GpuResult<&'static str> {
    Ok(Adapter::open(luid)?.precision().label())
}

pub fn probe(luid: &str) -> GpuResult<bool> {
    Ok(Adapter::open(luid)?.precision() != Precision::Float)
}

fn parse_luid(luid: &str) -> GpuResult<LUID> {
    let hex = luid
        .strip_prefix("0x")
        .filter(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("invalid DXGI LUID")?;
    let bits = u64::from_str_radix(hex, 16).map_err(|e| e.to_string())?;
    Ok(LUID {
        HighPart: (bits >> 32) as i32,
        LowPart: bits as u32,
    })
}

fn available_ram() -> GpuResult<u64> {
    let mut ram = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the output structure carries its actual size.
    unsafe { GlobalMemoryStatusEx(&mut ram) }.map_err(dx)?;
    Ok(ram.ullAvailPhys.saturating_sub(2048 * MIB))
}

fn usable_bytes(capacity: u64, budget: u64, in_use: u64) -> u64 {
    budget
        .min(capacity)
        .saturating_sub(in_use)
        .saturating_sub(DISPLAY_RESERVE)
}

impl Adapter {
    fn open(id: &str) -> GpuResult<Self> {
        let luid = parse_luid(id)?;
        // SAFETY: COM out parameters are typed by windows-rs and all
        // subsequent calls retain their owning factory/adapter/device.
        let factory: IDXGIFactory4 = unsafe { CreateDXGIFactory1() }.map_err(dx)?;
        // SAFETY: the LUID is a value. No user pointers are passed.
        let adapter: IDXGIAdapter3 = unsafe { factory.EnumAdapterByLuid(luid) }.map_err(dx)?;
        // SAFETY: GetDesc1 initializes a fixed-size DXGI descriptor.
        let desc = unsafe { adapter.GetDesc1() }.map_err(dx)?;
        let invalid = DXGI_ADAPTER_FLAG_REMOTE.0 | DXGI_ADAPTER_FLAG_SOFTWARE.0;
        if desc.AdapterLuid != luid || desc.Flags & invalid as u32 != 0 || desc.VendorId == 0x1414 {
            return Err(format!("{id}: not a local hardware adapter"));
        }
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: adapter is live and device receives an owned COM interface.
        unsafe { D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device) }.map_err(dx)?;
        let device = device.ok_or("D3D12CreateDevice returned no device")?;
        // SAFETY: returns a value from the live device.
        if unsafe { device.GetAdapterLuid() } != luid {
            return Err(format!("{id}: DXGI/D3D12 LUID mismatch"));
        }
        let mut arch = D3D12_FEATURE_DATA_ARCHITECTURE::default();
        // SAFETY: typed feature buffer for node 0 with exact length.
        unsafe {
            device.CheckFeatureSupport(
                D3D12_FEATURE_ARCHITECTURE,
                (&raw mut arch).cast(),
                size_of_val(&arch) as u32,
            )
        }
        .map_err(dx)?;
        let uma = arch.UMA.as_bool();
        let capacity = if uma {
            desc.SharedSystemMemory
        } else {
            desc.DedicatedVideoMemory
        };
        Ok(Self {
            device,
            adapter,
            capacity: capacity as u64,
            uma,
        })
    }

    fn precision(&self) -> Precision {
        let mut native = D3D12_FEATURE_DATA_D3D12_OPTIONS4::default();
        let mut model = D3D12_FEATURE_DATA_SHADER_MODEL {
            HighestShaderModel: D3D_SHADER_MODEL_6_2,
        };
        // SAFETY: each feature code has its corresponding typed buffer.
        let supports_half = unsafe {
            self.device.CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS4,
                (&raw mut native).cast(),
                size_of_val(&native) as u32,
            )
        }
        .is_ok()
            && native.Native16BitShaderOpsSupported.as_bool();
        // SAFETY: shader model input and output share the same structure.
        let model_known = unsafe {
            self.device.CheckFeatureSupport(
                D3D12_FEATURE_SHADER_MODEL,
                (&raw mut model).cast(),
                size_of_val(&model) as u32,
            )
        }
        .is_ok();
        if supports_half && model_known && model.HighestShaderModel.0 >= D3D_SHADER_MODEL_6_2.0 {
            return Precision::Native;
        }
        let mut opts = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
        // SAFETY: OPTIONS and the supplied structure match.
        if unsafe {
            self.device.CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS,
                (&raw mut opts).cast(),
                size_of_val(&opts) as u32,
            )
        }
        .is_ok()
            && opts.MinPrecisionSupport.0 & D3D12_SHADER_MIN_PRECISION_SUPPORT_16_BIT.0 != 0
        {
            Precision::Minimum
        } else {
            Precision::Float
        }
    }

    fn headroom(&self) -> GpuResult<u64> {
        let mut memory = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: query only the node whose command queues we use.
        unsafe {
            self.adapter
                .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut memory)
        }
        .map_err(dx)?;
        let budget = usable_bytes(self.capacity, memory.Budget, memory.CurrentUsage);
        if self.uma {
            Ok(budget.min(available_ram()?))
        } else {
            Ok(budget)
        }
    }
}

fn buffer(
    device: &ID3D12Device,
    bytes: u64,
    heap: D3D12_HEAP_TYPE,
    uav: bool,
) -> GpuResult<ID3D12Resource> {
    let props = D3D12_HEAP_PROPERTIES {
        Type: heap,
        CreationNodeMask: 1,
        VisibleNodeMask: 1,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: if uav {
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
        } else {
            D3D12_RESOURCE_FLAG_NONE
        },
        ..Default::default()
    };
    let initial = match heap {
        D3D12_HEAP_TYPE_UPLOAD => D3D12_RESOURCE_STATE_GENERIC_READ,
        D3D12_HEAP_TYPE_READBACK => D3D12_RESOURCE_STATE_COPY_DEST,
        _ => D3D12_RESOURCE_STATE_COMMON,
    };
    let mut resource = None;
    // SAFETY: buffer descriptors live through creation. No optimized
    // clear value is permitted or passed for these row-major resources.
    unsafe {
        device.CreateCommittedResource(
            &props,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            initial,
            None,
            &mut resource,
        )
    }
    .map_err(dx)?;
    resource.ok_or_else(|| "D3D12 created no buffer".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_luid_bits_are_preserved_and_indices_are_never_accepted() {
        let id = parse_luid("0x89ABCDEF12345678").unwrap();
        assert_eq!(id.HighPart as u32, 0x89ab_cdef);
        assert_eq!(id.LowPart, 0x1234_5678);
        for invalid in ["0", "0x0", "0x+123456789123456", "0xzzzzzzzzzyyyzzzz"] {
            assert!(parse_luid(invalid).is_err());
        }
    }

    #[test]
    fn desktop_reserve_survives_budget_shrink_and_overcommit() {
        let cap = 8192 * MIB;
        assert_eq!(usable_bytes(cap, 12_288 * MIB, MIB), 7679 * MIB);
        assert_eq!(usable_bytes(cap, 4096 * MIB, 1024 * MIB), 2560 * MIB);
        assert_eq!(usable_bytes(cap, 4096 * MIB, 3584 * MIB), 0);
        assert_eq!(usable_bytes(cap, 4096 * MIB, 5120 * MIB), 0);
    }

    #[test]
    fn golden_is_finite_exact_and_has_a_known_sum() {
        let values = expected_golden();
        assert_eq!(values.len(), 256);
        assert!(
            values
                .iter()
                .all(|n| n.fract() == 0. && (200.0..=287.0).contains(n))
        );
        assert_eq!(values.iter().sum::<f32>(), 65_561.);
        assert_eq!(values[..4], [281., 284., 266., 255.]);
    }
}
