use diag_model::{
    BenchConfig, BenchMode, BenchPreset, BenchProfileKind, BenchProfileResult,
    DriveBenchmarkReport, DriveStorageReport,
};
use serde_json::{from_value, json, to_value};

#[test]
fn legacy_storage_omits_absent_result_and_new_raw_data_round_trips() {
    let mut disk: DriveStorageReport =
        from_value(json!({"device_index": 3, "model":"Disk"})).unwrap();
    assert!(disk.last_benchmark.is_none());
    assert!(to_value(&disk).unwrap().get("last_benchmark").is_none());
    disk.last_benchmark = Some(DriveBenchmarkReport {
        profiles: vec![BenchProfileResult::default()],
        ..Default::default()
    });
    let value = to_value(&disk).unwrap();
    assert!(
        value["last_benchmark"]["profiles"][0]
            .get("write")
            .is_none()
    );
    assert_eq!(from_value::<DriveStorageReport>(value).unwrap(), disk);
}

#[test]
fn profiles_sizes_and_thread_counts_follow_the_two_matrices() {
    let config: BenchConfig = from_value(json!({})).unwrap();
    assert_eq!(config.mode, BenchMode::ReadOnlyRaw);
    assert_eq!(config.size_bytes(), 1 << 30);
    assert_eq!(
        config
            .profiles()
            .iter()
            .map(|p| (p.block_bytes(), p.queue_depth(), p.threads(), p.is_random()))
            .collect::<Vec<_>>(),
        [
            (1 << 20, 8, 1, false),
            (128 << 10, 32, 1, false),
            (4096, 32, 16, true),
            (4096, 1, 1, true)
        ]
    );
    let real = BenchConfig {
        preset: BenchPreset::RealWorld,
        ..config
    };
    assert_eq!(
        real.profiles(),
        [BenchProfileKind::Seq1MQ1T1, BenchProfileKind::Rnd4KQ1T1]
    );
    for size in [256, 1024, 4096, 8192] {
        for passes in [1, 3, 5] {
            BenchConfig {
                test_size_mib: size,
                passes,
                ..real.clone()
            }
            .validate()
            .unwrap();
        }
    }
    assert!(
        BenchConfig {
            mode: BenchMode::ReadWrite,
            ..real
        }
        .validate()
        .is_err()
    );
}
