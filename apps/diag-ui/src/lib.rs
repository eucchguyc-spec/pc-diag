//! Shared UI code and tests never inherit the executable's UAC manifest.
#![forbid(unsafe_code)]
mod ai_gpu;
mod app;
mod charts;
mod clock;
mod codes;
mod completion;
mod cpu_diag;
mod devices;
mod find;
mod jump;
mod monitor;
mod ram;
mod readiness;
mod rma;
mod rules;
mod sensors;
mod shell;
mod state;
mod theme;
mod timeline;
mod updates;
#[cfg(debug_assertions)]
mod verify;
mod views;
mod wireless;
pub use app::Desktop;
pub use theme::install;
#[cfg(debug_assertions)]
pub use verify::{map_benchmark, timeline_benchmark};
