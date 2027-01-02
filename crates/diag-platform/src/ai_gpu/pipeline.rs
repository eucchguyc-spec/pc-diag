use super::*;
use std::mem::ManuallyDrop;

fn root_signature(device: &ID3D12Device) -> GpuResult<ID3D12RootSignature> {
    let descriptor = |kind, register| D3D12_ROOT_PARAMETER {
        ParameterType: kind,
        Anonymous: D3D12_ROOT_PARAMETER_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR {
                ShaderRegister: register,
                RegisterSpace: 0,
            },
        },
        ..Default::default()
    };
    let params = [
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Constants: D3D12_ROOT_CONSTANTS {
                    Num32BitValues: 2,
                    ..Default::default()
                },
            },
            ..Default::default()
        },
        descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
        descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 1),
        descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
    ];
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        ..Default::default()
    };
    let mut bytes = None;
    // SAFETY: each parameter's union matches its type. The array remains
    // live through serialization and has no descriptor-table indirection.
    unsafe { D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut bytes, None) }
        .map_err(dx)?;
    let blob = bytes.ok_or("missing D3D12 root signature")?;
    // SAFETY: the serialized blob owns a contiguous initialized byte array
    // and remains alive until the signature is created.
    let data = unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
    };
    // SAFETY: data is the unmodified output of D3D12SerializeRootSignature.
    unsafe { device.CreateRootSignature(0, data) }.map_err(dx)
}

fn shader(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    bytes: &'static [u8],
) -> GpuResult<ID3D12PipelineState> {
    let mut desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root.clone())),
        CS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: bytes.as_ptr().cast(),
            BytecodeLength: bytes.len(),
        },
        ..Default::default()
    };
    // SAFETY: bytecode comes from our SDK build, the signature is retained
    // by desc through the call, and the typed output owns a separate COM ref.
    let result = unsafe { device.CreateComputePipelineState(&desc) };
    // SAFETY: windows-rs uses ManuallyDrop for this field. Release its one
    // cloned reference on both success and failure. Never read desc again.
    unsafe { ManuallyDrop::drop(&mut desc.pRootSignature) };
    result.map_err(dx)
}

pub(super) struct Kernels {
    pub root: ID3D12RootSignature,
    pub init: ID3D12PipelineState,
    pub prefill: ID3D12PipelineState,
    pub decode: ID3D12PipelineState,
    pub golden: ID3D12PipelineState,
    pub precision: Precision,
}

impl Kernels {
    pub fn new(adapter: &Adapter) -> GpuResult<Self> {
        let device = &adapter.device;
        let root = root_signature(device)?;
        let init = shader(
            device,
            &root,
            include_bytes!(concat!(env!("OUT_DIR"), "/Initialize_float.cso")),
        )?;
        let make = |precision| {
            macro_rules! kernel {
                ($entry:literal) => {{
                    let bytes: &'static [u8] = match precision {
                        Precision::Native => {
                            include_bytes!(concat!(env!("OUT_DIR"), "/", $entry, "_native.cso"))
                        }
                        Precision::Minimum => {
                            include_bytes!(concat!(env!("OUT_DIR"), "/", $entry, "_min16.cso"))
                        }
                        Precision::Float => {
                            include_bytes!(concat!(env!("OUT_DIR"), "/", $entry, "_float.cso"))
                        }
                    };
                    shader(device, &root, bytes)?
                }};
            }
            Ok::<Self, String>(Self {
                root: root.clone(),
                init: init.clone(),
                prefill: kernel!("Prefill"),
                decode: kernel!("Decode"),
                golden: kernel!("Golden"),
                precision,
            })
        };
        let precision = adapter.precision();
        match make(precision) {
            Err(error) if precision != Precision::Float => {
                // Only fall back if this device is still healthy.
                // SAFETY: HRESULT query on the retained device.
                unsafe { device.GetDeviceRemovedReason() }.map_err(dx)?;
                make(Precision::Float).map_err(|fallback| format!("{error}, FP32: {fallback}"))
            }
            result => result,
        }
    }
}
