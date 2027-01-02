//! Keep this integration test in its own process. An unrelated test holding
//! an MTA open can otherwise mask a stale WinRT activation factory.
#![cfg(windows)]

use diag_platform::wireless::{collect_inventory, collect_live};
use std::thread;

#[test]
fn repeated_radio_reads_survive_a_tick_and_fresh_workers() {
    for _ in 0..2 {
        thread::spawn(|| {
            // No controller is required on CI. A failed optional radio probe
            // must degrade gracefully, even if the same worker scans again.
            let full = collect_inventory();
            let wired = full.lan_adapters.iter().filter(|a| a.online()).count();
            assert_eq!(full.power_audit.len(), 5 + 2 * wired);
            for (key, count) in [
                ("pcie_aspm", 1),
                ("usb_selective_suspend", 1),
                ("device_power", 1),
                ("fast_startup", 1),
                ("bthserv", 1),
                ("lan_eee", wired),
                ("lan_pnp_capabilities", wired),
            ] {
                assert_eq!(
                    full.power_audit.iter().filter(|v| v.key == key).count(),
                    count,
                    "{key}"
                );
            }
            for _ in 0..2 {
                let live = collect_live();
                assert!(live.power_audit.is_empty());
            }
        })
        .join()
        .expect("wireless inventory worker failed");
    }
}
