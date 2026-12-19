//! Optional signed PawnIO telemetry. No activation at import or inventory time.
mod decoders;
mod manager;
mod trust;
pub use manager::{
    PawnioSession, inspect_pawnio, pawnio_advisory, probe_pawnio, service_after_shutdown,
};
pub use trust::{MODULES, PORTABLE_FILES, check_portable_files, run_pawnio_installer};
