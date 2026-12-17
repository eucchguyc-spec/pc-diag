//! Optional signed PawnIO telemetry. No activation at import or inventory time.
mod decoders;
mod manager;
mod trust;
pub use manager::{PawnioSession, service_after_shutdown};
pub use trust::{PORTABLE_FILES, check_portable_files};

/// A user-initiated retry of the read-only service query. Never opens a session.
pub fn recheck_pawnio_gate() -> diag_model::PawnioStatus {
    use diag_model::PawnioStatus;
    match manager::detect_active_anticheat() {
        Ok(detected) if detected.is_empty() => PawnioStatus::Disabled,
        Ok(detected) => PawnioStatus::BlockedByAntiCheat { detected },
        Err(reason) => PawnioStatus::LoadFailed { reason },
    }
}
