//! Group-relative, hardware-verified Windows processor identities.
mod affinity;
mod firmware;
mod layout;
mod whea;

pub use affinity::{AffinityGuard, pin};
pub use firmware::assess_cpu_microcode;
pub(crate) use layout::cpu_set_bytes;
pub use whea::{WheaMonitor, parse_whea_processor_event};

use diag_model::{CpuTopologyMap, MicrocodeAssessment};
use std::io;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Keep discovery off the caller's thread. In particular the default Windows
/// 11 all-group affinity cannot be fully represented in one GROUP_AFFINITY.
pub fn detect() -> io::Result<(CpuTopologyMap, MicrocodeAssessment)> {
    std::thread::Builder::new()
        .name("diag-cpu-topology".into())
        .spawn(|| {
            let (name, signature, intel) = firmware::identity();
            let microcode = assess_cpu_microcode(&name, signature, intel, firmware::revision());
            let mut topology = layout::enumerate()?;
            topology.processor_name = name;
            topology.cpuid_signature = if signature == 0 {
                "N/A".into()
            } else {
                format!("0x{signature:08X}")
            };
            Ok((topology, microcode))
        })?
        .join()
        .map_err(|_| io::Error::other("CPU:TopologyWorker"))?
}
