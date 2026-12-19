use super::*;
use egui::{Event, FullOutput, Key, Modifiers, PointerButton, Pos2, RawInput, Shape};

fn render(
    ctx: &Context,
    s: &mut State,
    events: Vec<Event>,
    size: [f32; 2],
    can_install: bool,
) -> FullOutput {
    ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(size[0], size[1]))),
            events,
            ..Default::default()
        },
        |ctx| {
            crate::shell::show(ctx, s);
            if s.updates.visible {
                modal(ctx, s, can_install, true);
            }
        },
    )
}

fn point(out: &FullOutput, name: &str) -> Pos2 {
    out.shapes
        .iter()
        .find_map(|item| {
            if let Shape::Text(text) = &item.shape
                && text.galley.text() == name
            {
                let pos = text.pos + text.galley.size() * 0.5;
                assert!(item.clip_rect.contains(pos), "offscreen {name}");
                return Some(pos);
            }
            None
        })
        .unwrap_or_else(|| panic!("Missing {name}"))
}

fn click(ctx: &Context, s: &mut State, name: &str, can_install: bool) {
    let size = [960., 560.];
    // The modal is recentered after its dynamic content changes.
    for _ in 0..3 {
        render(ctx, s, vec![], size, can_install);
    }
    let out = render(ctx, s, vec![], size, can_install);
    let pos = point(&out, name);
    for e in [
        Event::PointerMoved(pos),
        button(pos, true),
        button(pos, false),
    ] {
        render(ctx, s, vec![e], size, can_install);
    }
}
fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        modifiers: Modifiers::NONE,
        pressed,
    }
}

#[test]
fn dns_failure_is_not_reported_as_a_github_outage() {
    let message = "UpdateNetworkUnavailable [DnsTimeout app.github attempts=2]";
    for lang in [Lang::Zh, Lang::En] {
        let hint = explanation(lang, message).unwrap();
        assert!(hint.contains("DNS"));
        assert!(!hint.contains("GitHub"));
        assert_ne!(Some(hint), explanation(lang, "UpdateSignatureInvalid"));
        assert_ne!(Some(hint), explanation(lang, "UpdateHTTP 504"));
    }
}

#[test]
fn update_and_rule_failures_use_the_same_bilingual_codes() {
    for lang in [Lang::Zh, Lang::En] {
        for code in [
            "DnsTimeout",
            "DnsFailure",
            "ConnectTimeout",
            "ResponseTimeout",
            "BodyTimeout",
            "TotalTimeout",
            "ConnectionLost",
            "TlsFailure",
            "TransportError",
        ] {
            let message = format!("UpdateNetworkUnavailable [{code} app.github attempts=2]");
            let text = explanation(lang, &message).unwrap();
            assert_eq!(Some(text), failure_reason(lang, code));
            assert!(!text.contains("app.github"));
        }
        assert!(
            failure_reason(lang, "UpdateHTTP 503")
                .unwrap()
                .contains("503")
        );
        assert!(
            failure_reason(lang, "UpdateSignatureInvalid")
                .unwrap()
                .contains("Ed25519")
        );
        assert!(
            failure_reason(lang, "UpdateAssetHashMismatch")
                .unwrap()
                .contains("SHA-256")
        );
        assert!(failure_reason(lang, "untrusted text").is_none());
    }
}

#[test]
fn rules_failure_is_nonblocking_and_does_not_change_the_application_offer() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut state = State {
        lang: Lang::En,
        ..Default::default()
    };
    fixture(&mut state, 1);
    state.rules.status.last_outcome = "failed".into();
    state.rules.status.last_error = Some("DnsTimeout".into());
    render(&ctx, &mut state, vec![], [960., 560.], true);
    let out = render(&ctx, &mut state, vec![], [960., 560.], true);
    point(&out, "DNS lookup timed out · Rules retained");
    point(&out, "Download and restart");
    assert!(state.actions.is_empty() && state.error.is_none());
    assert!(state.updates.offered().is_some());
}

#[test]
fn rule_controls_never_install_or_skip_the_program() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut state = State {
        lang: Lang::En,
        ..Default::default()
    };
    fixture(&mut state, 1);
    click(&ctx, &mut state, "Check rules", false);
    assert!(matches!(state.actions.pop(), Some(Action::CheckRules)));
    click(&ctx, &mut state, "Auto-update rules", false);
    assert!(matches!(
        state.actions.pop(),
        Some(Action::ToggleRules(false))
    ));
    state.rules.checking = true;
    click(&ctx, &mut state, "Check rules", true);
    assert!(state.actions.is_empty());
    assert!(state.updates.visible);
}

#[test]
fn header_check_is_separate_from_diagnostics_and_automatic_errors_stay_quiet() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = State {
        lang: Lang::En,
        job: Some(crate::state::Job::Session),
        ..Default::default()
    };
    s.updates
        .accept_startup(UpdateState::Checking, false, false);
    s.updates.fail("UpdateNetworkUnavailable".into());
    assert!(!s.updates.finish());
    assert!(!s.updates.visible && s.error.is_none());
    click(&ctx, &mut s, concat!("v", env!("CARGO_PKG_VERSION")), false);
    assert!(s.updates.visible);
    assert!(matches!(
        s.actions.as_slice(),
        [Action::Update(Intent::Check)]
    ));
    assert_eq!(s.job, Some(crate::state::Job::Session));
}

#[test]
fn manual_failure_only_offers_a_prevalidated_repository_link() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut state = State {
        lang: Lang::En,
        ..Default::default()
    };
    state.updates.visible = true;
    state.updates.fail("UpdateRepositoryNotConfigured".into());
    render(&ctx, &mut state, vec![], [960., 560.], true);
    let out = render(&ctx, &mut state, vec![], [960., 560.], true);
    point(&out, "No GitHub release repository is configured.");
    assert!(
        out.shapes
            .iter()
            .all(|s| !matches!(&s.shape,Shape::Text(t) if t.galley.text()=="Open GitHub Releases"))
    );
    state.updates.releases = Some("https://github.com/owner/project/releases".into());
    state.updates.fail("UpdateSignatureInvalid".into());
    let out = render(&ctx, &mut state, vec![], [960., 560.], true);
    point(&out, "Open GitHub Releases");
    assert!(state.updates.offered().is_none());
    assert!(out.shapes.iter().all(
        |s| !matches!(&s.shape,Shape::Text(t) if t.galley.text()=="Ed25519 signature verified")
    ));
}

#[test]
fn only_verified_offer_enables_install_and_skip() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut state = State {
        lang: Lang::En,
        ..Default::default()
    };
    fixture(&mut state, 0);
    click(&ctx, &mut state, "Update v999.0.1", false);
    assert!(state.updates.visible && state.actions.is_empty());
    click(&ctx, &mut state, "Download and restart", false);
    assert!(state.actions.is_empty());
    click(&ctx, &mut state, "Download and restart", true);
    assert!(matches!(
        state.actions.pop(),
        Some(Action::Update(Intent::Install))
    ));
    click(&ctx, &mut state, "Skip version", true);
    assert!(matches!(
        state.actions.pop(),
        Some(Action::Update(Intent::Skip))
    ));
    fixture(&mut state, 4);
    let out = render(&ctx, &mut state, vec![], [960., 560.], true);
    assert!(state.updates.offered().is_none());
    assert!(
        out.shapes
            .iter()
            .all(|s| !matches!(&s.shape,Shape::Text(t) if t.galley.text()=="Download and restart"))
    );
    point(&out, "Open GitHub Releases");
}

#[test]
fn progress_stays_finite_and_only_completed_install_may_restart() {
    assert_eq!(progress(1, 0, 0.).0, 0.);
    assert_eq!(progress(120, 90, 0.001).0, 1.);
    assert_eq!(
        progress(32_000_000, 64_000_000, 4.).1,
        "50%  ·  32.00 / 64.00 MB  ·  8.00 MB/s"
    );
    let mut s = State::default();
    fixture(&mut s, 3);
    assert!(s.updates.installing() && s.updates.manifest().is_some());
    s.updates.fail("UpdateSignatureInvalid".into());
    assert!(!s.updates.finish());
    assert!(s.updates.manifest().is_none());
    s.updates.begin(Intent::Check);
    s.updates.accept(UpdateState::ReadyToRestart {
        version: "0.7.1".into(),
    });
    assert!(!s.updates.finish());
    fixture(&mut s, 3);
    s.updates.accept(UpdateState::ReadyToRestart {
        version: "0.7.1".into(),
    });
    assert!(s.updates.finish());
    assert!(!s.updates.finish());
}

#[test]
fn both_languages_and_viewports_keep_update_actions_onscreen_and_escape_safe() {
    for lang in [Lang::Zh, Lang::En] {
        for size in [[960., 560.], [1000., 600.], [1240., 720.], [1480., 900.]] {
            let ctx = Context::default();
            theme::install(&ctx);
            let mut state = State {
                lang,
                ..Default::default()
            };
            let escape = Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            };
            for index in [1, 2, 3, 4, 5, 7, 8, 9] {
                fixture(&mut state, index);
                render(&ctx, &mut state, vec![], size, true);
                let out = render(&ctx, &mut state, vec![], size, true);
                let label = match index {
                    1 => lang.t("立即更新並重開", "Download and restart"),
                    2 => lang.t("Ed25519 簽章已驗證", "Ed25519 signature verified"),
                    3 => lang.t("驗證 SHA-256 中…", "Verifying SHA-256…"),
                    4 | 7 => lang.t("前往 GitHub Releases", "Open GitHub Releases"),
                    8 => lang.t(
                        "目前目錄唯讀，僅本次啟動略過",
                        "Read-only location. Skipped for this session only.",
                    ),
                    9 => lang.t("重設", "Reset"),
                    _ => "PawnIO:AbortSharedInUse",
                };
                let pos = point(&out, label);
                assert!(pos.x < size[0] && pos.y < size[1]);
                render(&ctx, &mut state, vec![escape.clone()], size, true);
                assert_eq!(state.updates.visible, matches!(index, 2 | 3));
                if matches!(index, 1 | 4 | 7 | 9) {
                    assert!(matches!(
                        state.actions.pop(),
                        Some(Action::Update(Intent::Later))
                    ));
                }
                assert!(state.actions.is_empty());
            }
        }
    }
}

fn offer() -> UpdateState {
    UpdateState::UpdateAvailable {
        manifest: UpdateManifest {
            version: "999.0.1".into(),
            ..Default::default()
        },
    }
}

#[test]
fn quiet_startup_failures_do_not_touch_rules_or_existing_manual_state() {
    let mut s = State::default();
    let rules = s.rules.status.clone();
    for status in [
        UpdateState::Failed {
            message: "UpdateNetworkUnavailable".into(),
        },
        UpdateState::Failed {
            message: "UpdatePublicKeyNotBound".into(),
        },
        UpdateState::Failed {
            message: "UpdateHTTP 503".into(),
        },
        UpdateState::Checking,
        UpdateState::UpToDate {
            checked_at_utc: std::time::SystemTime::now().into(),
        },
        UpdateState::Skipped {
            version: "999.0.1".into(),
        },
        UpdateState::UpdateAvailable {
            manifest: UpdateManifest {
                version: "invalid".into(),
                ..Default::default()
            },
        },
    ] {
        s.updates.accept_startup(status, false, false);
        assert!(!s.updates.visible && s.updates.candidate().is_none() && s.error.is_none());
    }
    assert_eq!(s.rules.status, rules);
    s.updates.skipped_version = "v999.0.1".into();
    s.updates.accept_startup(offer(), false, false);
    assert!(s.updates.candidate().is_none());
    s.updates.begin(Intent::Check);
    s.updates.visible = true;
    s.updates.accept_startup(offer(), false, false);
    assert!(matches!(s.updates.status, UpdateState::Checking));
    s.updates.accept(offer());
    assert!(!s.updates.finish());
    assert!(s.updates.offered().is_some() && s.updates.visible);
}

#[test]
fn later_keeps_the_verified_badge_and_can_reopen_during_the_same_session() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = State {
        lang: Lang::En,
        ..Default::default()
    };
    s.updates.accept_startup(offer(), false, false);
    assert!(s.updates.visible);
    click(&ctx, &mut s, "Remind later", true);
    assert!(!s.updates.visible && s.updates.offered().is_some());
    assert!(matches!(
        s.actions.pop(),
        Some(Action::Update(Intent::Later))
    ));
    assert!(s.updates.skipped_version.is_empty());
    s.updates.accept_startup(offer(), false, true);
    assert!(!s.updates.visible);
    click(&ctx, &mut s, "Update v999.0.1", true);
    assert!(s.updates.visible && s.actions.is_empty());
}

#[test]
fn startup_toggle_and_reset_dispatch_independent_actions() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = State {
        lang: Lang::En,
        ..Default::default()
    };
    fixture(&mut s, 9);
    click(&ctx, &mut s, "Check for updates at startup", true);
    assert!(matches!(
        s.actions.pop(),
        Some(Action::Update(Intent::SetStartup(true)))
    ));
    click(&ctx, &mut s, "Reset", true);
    assert!(matches!(
        s.actions.pop(),
        Some(Action::Update(Intent::ResetSkip))
    ));
    assert!(s.updates.offered().is_some() && s.actions.is_empty());
}

#[test]
fn manual_download_offers_can_be_skipped_but_cannot_install() {
    for idx in [4, 7] {
        let ctx = Context::default();
        theme::install(&ctx);
        let mut s = State {
            lang: Lang::En,
            ..Default::default()
        };
        fixture(&mut s, idx);
        let status = s.updates.status.clone();
        s.updates.visible = false;
        s.updates.accept_startup(status, false, false);
        assert!(s.updates.visible && s.updates.offered().is_none());
        assert!(s.updates.candidate().is_some());
        click(&ctx, &mut s, "Skip version", true);
        assert!(matches!(
            s.actions.pop(),
            Some(Action::Update(Intent::Skip))
        ));
        click(&ctx, &mut s, "Remind later", true);
        assert!(matches!(
            s.actions.pop(),
            Some(Action::Update(Intent::Later))
        ));
        assert!(s.actions.is_empty());
    }
}
