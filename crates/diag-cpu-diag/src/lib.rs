//! Bounded deterministic work in a disposable, pinned child for each logical target.
extern crate alloc;
#[cfg(windows)]
mod engine;
#[cfg(windows)]
mod isolation;
mod kernels;
#[cfg(windows)]
pub use engine::run;
#[cfg(windows)]
#[doc(hidden)]
pub use engine::run_checked;
#[cfg(windows)]
pub use isolation::{check_selected_workers, check_workers, worker_entry};
