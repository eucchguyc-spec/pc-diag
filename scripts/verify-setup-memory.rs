//! Compile the *production* deployment kernel independently of all Win32,
//! filesystem, Registry, process and other std APIs. Only core + alloc are linked.
//! Run with rustc --edition=2024 --crate-type=lib --emit=metadata -Dwarnings.
#![no_std]
#![forbid(unsafe_code)]
extern crate alloc;

#[path = "../crates/diag-cpu-diag/src/kernels/checksum.rs"]
mod checksum;
use checksum::{Digest, Sequence};
#[path = "../crates/diag-cpu-diag/src/kernels/setup/mod.rs"]
mod setup;

pub fn known_answer() -> bool {
    let Some(mut job) = setup::Deployment::new() else {
        return false;
    };
    matches!(job.checked(0), Ok((expected, Some(actual))) if actual == expected)
}
