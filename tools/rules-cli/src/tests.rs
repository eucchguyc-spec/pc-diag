use crate::{
    sync::{self, Kind, parse},
    *,
};

const BOTH: &str = r#"
| Code | Name and reference link |
|------|-------------------------|
| 0x124 | [**WHEA\_UNCORRECTABLE\_ERROR**](bug-check-0x124.md) |
| 0x1A  | [**MEMORY\_MANAGEMENT**](bug-check-0x1a.md) |
"#;
const LIVE: &str = "| Code | Name |\n|---|---|\n| 0x141 | VIDEO_ENGINE_TIMEOUT_DETECTED |";

fn day() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 18).unwrap()
}

fn fixture() -> (tempfile::TempDir, PathBuf, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rules.json");
    let raw = r#"{
    "schema_version": 1, "db_version": 2026121801, "entries": [
      { "id":"custom-124","title":"my title","domain":"event","severity":"critical","spec":"my spec","causes":["A","B"],"check":"custom check","source":"curated","needs_review":false,"updated_at":"2026-12-18","match_criteria":{"bugcheck_code":"0x00000124"} },
      { "id":"custom-141","title":"CUSTOM","domain":"gpu","severity":"warning","spec":"live","causes":[],"check":"WER","source":"curated","needs_review":false,"updated_at":"2026-12-18","match_criteria":{"live_dump_code":"0x00000141"} }
    ]
    }"#;
    fs::write(&path, raw).unwrap();
    (dir, path, raw.into())
}

fn sample(kind: Kind) -> io::Result<std::collections::BTreeMap<u32, String>> {
    parse(if kind == Kind::BugCheck { BOTH } else { LIVE })
}

#[test]
fn curated_stop_code_is_unchanged_and_only_missing_symbols_are_added() {
    let (_d, path, raw) = fixture();
    let original = Database::open(&path).unwrap().parsed;
    let o = sync::synchronize(&path, 1, false, sample, day()).unwrap();
    assert_eq!(o, "result=updated\nnew_count=1\ndb_version=2026121802\n");
    let updated = Database::open(&path).unwrap();
    assert_eq!(&updated.parsed.entries[..2], &original.entries);
    let text = fs::read_to_string(&path).unwrap();
    for line in raw.lines().filter(|s| s.contains("custom-")) {
        assert!(text.contains(line.trim().trim_end_matches(',')));
    }
    let entry = &updated.parsed.entries[2];
    assert_eq!(
        entry.match_criteria.bugcheck_code.as_deref(),
        Some("0x0000001A")
    );
    assert_eq!(entry.title, "MEMORY_MANAGEMENT");
    assert_eq!(entry.severity, "info");
    assert_eq!(entry.source, "upstream-auto");
    assert!(entry.needs_review);
    let again = sync::synchronize(&path, 0, false, sample, day()).unwrap();
    assert_eq!(
        again,
        "result=no_changes\nnew_count=0\ndb_version=2026121802\n"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
}

#[test]
fn two_live_dump_tables_and_split_symbol_keep_numeric_namespaces_distinct() {
    let (_d, path, _) = fixture();
    let live =
        format!("{LIVE}\n\nOther codes\n\n| Code | Name |\n|---|---|\n| 0x124 | SAME_NUMBER |\n");
    let load = |kind| parse(if kind == Kind::BugCheck { BOTH } else { &live });
    sync::synchronize(&path, 2, false, load, day()).unwrap();
    let db = Database::open(&path).unwrap().parsed;
    assert_eq!(db.entries.len(), 4);
    let live = &db.entries[3];
    assert_eq!(
        live.match_criteria.live_dump_code.as_deref(),
        Some("0x00000124")
    );
    assert!(live.match_criteria.bugcheck_code.is_none());
    let split = parse("| Code | Name |\n|---|---|\n| 0xDF | I[**MPERSONATING\\_WORKER\\_THREAD**](bug-check-0xdf.md) |").unwrap();
    assert_eq!(split[&0xDF], "IMPERSONATING_WORKER_THREAD");
}

#[test]
fn dry_run_circuit_breaker_and_all_bad_sources_leave_file_untouched() {
    let (_d, path, raw) = fixture();
    let dry = sync::synchronize(&path, 1, true, sample, day()).unwrap();
    assert_eq!(dry, "result=dry_run\nnew_count=1\ndb_version=2026121801\n");
    assert!(sync::synchronize(&path, 0, false, sample, day()).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), raw);
    for response in [
        "",
        "no codes",
        "| Code | Name |\n|---|---|",
        "| Code | Name |\n|---|---|\n| 0x1 | A |\n| 0x12 |",
        "| Code | Name |\n|---|---|\n| 0x1 | A |\n| 0x01 | B |",
    ] {
        let load = |kind| {
            if kind == Kind::BugCheck {
                sample(kind)
            } else {
                parse(response)
            }
        };
        assert!(sync::synchronize(&path, 50, false, load, day()).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);
    }
    for row in [
        "| 0x000000001 | TOO_LONG |",
        "| 0xG | INVALID |",
        "| 0xAA | [**BAD**](https://bad.example/) |",
        "| 0x1 | BAD=OUTPUT |",
        "| 0x1 | <script> |",
    ] {
        assert!(parse(&format!("{BOTH}{row}")).is_err());
    }
    assert!(sync::page(Kind::LiveDump, LIVE).is_err());
    let short = format!("## Kernel live dump codes\n{}\n{LIVE}", "x".repeat(5000));
    assert!(sync::page(Kind::LiveDump, &short).is_err());
    let fault = |_| Err(io::Error::other("HTTP 503"));
    assert!(sync::synchronize(&path, 50, false, fault, day()).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), raw);
}

#[test]
fn bump_uses_utc_day_sequence_and_does_not_overwrite_concurrent_edits() {
    assert_eq!(next_version(2026121701, day()).unwrap(), 2026121801);
    assert_eq!(next_version(2026121801, day()).unwrap(), 2026121802);
    assert!(next_version(2026121899, day()).is_err());
    let (_d, path, _) = fixture();
    let db = Database::open(&path).unwrap();
    let revised = db.revised(&[], day()).unwrap();
    fs::write(&path, "changed").unwrap();
    assert!(db.commit(&revised).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "changed");
}

#[test]
fn validation_rejects_nonincreasing_versions_bad_codes_repeated_ids_and_commands() {
    let (_d, path, raw) = fixture();
    let check = |version| {
        Command::Validate {
            path: path.clone(),
            prev_version: Some(version),
        }
        .run(&mut Vec::new())
    };
    check(2026121701).unwrap();
    assert!(check(2026121801).is_err());
    for invalid in [
        raw.replace("custom-141", "custom-124"),
        raw.replace("0x00000124", "0xZZ"),
        raw.replace("\"entries\":", "\"exec\":\"x\",\"entries\":"),
        raw.replace("\"id\":", "\"cmd\":\"x\",\"id\":"),
        raw.replace("\"bugcheck_code\":", "\"script\":\"x\",\"bugcheck_code\":"),
    ] {
        fs::write(&path, invalid).unwrap();
        assert!(check(2026121701).is_err());
    }
}

#[test]
fn output_alias_is_rejected_before_network_or_any_write() {
    let (dir, path, raw) = fixture();
    let linked = dir.path().join("output");
    // Some sandboxed Windows volumes deny creating hard links. The guard
    // checks file content, so exercise the same branch with identical bytes.
    if fs::hard_link(&path, &linked).is_err() {
        fs::copy(&path, &linked).unwrap();
    }
    for target in [&path, &linked] {
        let err = sync::run(&path, 50, true, Some(target), &mut Vec::new()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);
    }
}

#[test]
fn only_complete_reference_sections_can_supply_symbols() {
    let rows = (1..=25)
        .map(|code| format!("| 0x{code:X} | TEST_SYMBOL |\n"))
        .collect::<String>();
    let page = format!(
        "{}\n{LIVE}\n\n## Kernel live dump codes\n| Code | Name |\n|---|---|\n{rows}\n",
        "x".repeat(5000)
    );
    assert!(sync::page(Kind::LiveDump, &page).is_err());
    let parsed = sync::page(Kind::LiveDump, &format!("{page}## See also\n")).unwrap();
    assert_eq!(parsed.len(), 25);
    assert!(!parsed.contains_key(&0x141));
}

#[test]
fn workflow_only_signs_after_validation_and_git_write() {
    let flow = include_str!("../../../.github/workflows/rules-auto-pipeline.yml");
    let (prepare, sign) = flow
        .split_once("- name: Sign the validated database manifest")
        .unwrap();
    assert!(!prepare.contains("UPDATE_SIGNING_PRIVATE_KEY"));
    assert_eq!(flow.matches("secrets.").count(), 1);
    assert!(prepare.contains("git pull --rebase origin main"));
    assert!(prepare.contains("rules sync-upstream"));
    assert!(prepare.contains("rules validate"));
    assert!(prepare.contains("persist-credentials: false"));
    assert!(sign.contains("--require-embedded"));
    for action in [
        "actions/checkout@v7",
        "actions/upload-pages-artifact@v5",
        "actions/deploy-pages@v5",
    ] {
        assert!(flow.contains(action));
    }
    for prohibited in [
        "git tag",
        "gh release",
        "releases/latest",
        "contents: read-all",
    ] {
        assert!(!flow.contains(prohibited));
    }
    let (job1, job2) = flow.split_once("\n  deploy_pages:").unwrap();
    assert!(job1.contains("contents: write"));
    assert!(!job1.contains("id-token: write"));
    assert!(job2.contains("pages: write") && job2.contains("id-token: write"));
    assert!(!job2.contains("contents: write"));
}
