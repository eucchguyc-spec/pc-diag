//! Bounded check only. The deployment child compares its own OS write
//! counters before allocation and after teardown. Failure is a nonzero exit.
#![cfg(windows)]
use std::process::Command;

#[test]
fn isolated_deployment_verifies_a_block_without_process_writes() {
    let output = Command::new(env!("CARGO_BIN_EXE_diag-cli"))
        .args([
            "--no-elevate",
            "cpu-diag",
            "--only",
            "win-setup",
            "--cores",
            "all",
            "--check-workers",
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let plan: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["verified_kernels"], 1);
    assert_eq!(plan["config"]["stages"].as_array().unwrap().len(), 1);
    assert_eq!(
        plan["config"]["stages"][0]["kind"],
        "WindowsSetupSimulation"
    );
    assert!(plan.get("overall_passed").is_none());
}
