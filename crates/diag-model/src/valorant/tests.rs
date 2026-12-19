use super::*;

fn services(vgk: &str, vgc: &str) -> VanguardServiceState {
    VanguardServiceState {
        vgk_status: vgk.into(),
        vgc_status: vgc.into(),
        vgk_start_type: "System".into(),
        vgc_start_type: "Manual".into(),
        installed: true,
    }
}

#[test]
fn compatibility_follows_service_evidence_including_legacy_snapshots() {
    use VanguardCondition::*;
    for (a, b, want) in [
        ("Not Installed", "Not Installed", NotInstalled),
        ("Not Installed", "Running", Incomplete),
        ("Running", "Not Installed", Incomplete),
        ("Unavailable", "Not Installed", Unknown),
        ("Unknown", "Unavailable", Unknown),
        ("StartPending", "Running", Transitioning),
        ("Running", "StopPending", Transitioning),
        ("Paused", "Running", Paused),
        ("Stopped", "Running", Stopped),
        ("Running", "Stopped", Stopped),
        ("Running", "Running", Running),
    ] {
        let mut s = services(a, b);
        if a == "Not Installed" || a == "Unavailable" || a == "Unknown" {
            s.vgk_start_type = "—".into()
        }
        if b == "Not Installed" || b == "Unavailable" {
            s.vgc_start_type = "—".into()
        }
        assert_eq!(s.condition(), want, "{a}, {b}");
    }
    assert_eq!(VanguardServiceState::default().condition(), Unknown);
    let mut both = services("Running", "Running");
    both.vgk_start_type = "Unavailable".into();
    assert_eq!(both.condition(), Unknown);
    both.vgc_start_type = "Disabled".into();
    assert_eq!(both.condition(), Disabled);
    assert!(services("Running", "Stopped").stopped_on_demand_only());
    assert!(!services("Stopped", "Running").stopped_on_demand_only());
    let before:ValorantReadinessReport=serde_json::from_str(r#"{"overall":"Ready","vanguard_services":{"installed":false,"vgk_status":"Not Installed","vgc_status":"Not Installed"}}"#).unwrap();
    assert!(before.runtime.is_none());
    assert_eq!(
        before.launch_observation(),
        ValorantLaunchObservation::VanguardNotInstalled
    );
    assert_eq!(
        before.launch_summary(false),
        "Vanguard 未安裝，無法驗證遊戲啟動"
    );
}

#[test]
fn service_and_process_presence_is_not_a_launch_or_incompatibility_verdict() {
    use ValorantLaunchObservation::*;
    let mut r = ValorantRuntimeEvidence {
        vanguard: services("Running", "Running"),
        pawnio_service: "Running".into(),
        managed_pawnio_service: "Not Installed".into(),
        ..Default::default()
    };
    assert_eq!(r.launch_observation(), GameUnknown);
    r.valorant_game_running = Some(false);
    r.riot_client_running = Some(true);
    assert_eq!(r.launch_observation(), VanguardOnly);
    r.valorant_launcher_running = Some(true);
    assert_eq!(r.launch_observation(), LauncherOnly);
    r.valorant_game_running = Some(true);
    assert_eq!(r.launch_observation(), GameAndVanguardObserved);
    assert!(r.launch_summary(true).contains("unverified"));
    assert!(
        r.rows(true)
            .iter()
            .any(|(k, v)| *k == "PawnIO" && v == "Running")
    );
    r.pawnio_service = "Stopped".into();
    assert_eq!(r.launch_observation(), GameAndVanguardObserved);
    r.vanguard.vgc_status = "Stopped".into();
    assert_eq!(r.launch_observation(), VanguardStopped);
}

#[test]
fn no_runtime_never_invents_running_or_missing() {
    let r: ValorantReadinessReport = serde_json::from_str("{}").unwrap();
    assert_eq!(
        r.launch_observation(),
        ValorantLaunchObservation::VanguardUnknown
    );
    assert!(r.launch_summary(true).contains("unknown"));
}
