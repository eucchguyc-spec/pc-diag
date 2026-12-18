//! Parse two MicrosoftDocs code tables as inert data. Links, prose, command
//! examples and HTML are never imported or evaluated.
use crate::{Database, invalid};
use chrono::NaiveDate;
use diag_model::{KnownErrorMatchCriteria, KnownErrorRule};
use diag_updater::rules_updater::{
    BUGCHECK_URL, LIVE_DUMP_URL, fetch_upstream_markdown, parse_rule_code,
};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub(super) enum Kind {
    BugCheck,
    LiveDump,
}

impl Kind {
    fn url(self) -> &'static str {
        match self {
            Self::BugCheck => BUGCHECK_URL,
            Self::LiveDump => LIVE_DUMP_URL,
        }
    }

    fn make(self, code: u32, symbol: String, date: NaiveDate) -> KnownErrorRule {
        let hex = format!("0x{code:08X}");
        let mut criteria = KnownErrorMatchCriteria::default();
        let (prefix, spec, check) = match self {
            Self::BugCheck => {
                criteria.bugcheck_code = Some(hex.clone());
                (
                    "bugcheck",
                    "Windows Bug Check",
                    "核對系統事件 1001 及相應的記憶體傾印。",
                )
            }
            Self::LiveDump => {
                criteria.live_dump_code = Some(hex.clone());
                (
                    "livedump",
                    "Windows Kernel Live Dump",
                    "核對 LiveKernelReports 及相應的 WER 紀錄。",
                )
            }
        };
        KnownErrorRule {
            id: format!("{prefix}-{hex}"),
            domain: "event".into(),
            match_criteria: criteria,
            severity: "info".into(),
            title: symbol,
            spec: format!("{spec} {hex}"),
            causes: Vec::new(),
            check: check.into(),
            source: "upstream-auto".into(),
            needs_review: true,
            updated_at: date.to_string(),
        }
    }
}

fn cells(line: &str) -> io::Result<(&str, &str)> {
    line.strip_prefix('|')
        .and_then(|s| s.strip_suffix('|'))
        .and_then(|s| s.split_once('|'))
        .filter(|(_, b)| !b.contains('|'))
        .map(|(a, b)| (a.trim(), b.trim()))
        .ok_or_else(|| invalid("malformed upstream Markdown row"))
}

fn symbol(cell: &str) -> io::Result<String> {
    let label = if let Some((prefix, link)) = cell.split_once('[') {
        // 0xDF in the official reference starts I[**MPERSONATING...**].
        let (label, target) = link
            .split_once("](")
            .ok_or_else(|| invalid("broken symbol link"))?;
        let target = target
            .strip_suffix(".md)")
            .ok_or_else(|| invalid("unexpected link"))?;
        if target.is_empty()
            || !target
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || !(prefix.is_empty() || prefix == "I" && label.starts_with("**MPERSONATING"))
        {
            return Err(invalid("unexpected symbol markup"));
        }
        (prefix, label)
    } else {
        ("", cell)
    };
    let text = label
        .1
        .strip_prefix("**")
        .and_then(|s| s.strip_suffix("**"))
        .unwrap_or(label.1);
    let name = format!("{}{}", label.0, text.replace("\\_", "_"));
    if name.len() > 128
        || !name.starts_with(|c: char| c.is_ascii_uppercase())
        || !name
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
    {
        return Err(invalid("invalid Microsoft symbol"));
    }
    Ok(name)
}

pub(super) fn parse(text: &str) -> io::Result<BTreeMap<u32, String>> {
    let mut codes = BTreeMap::new();
    let mut lines = text.lines().map(str::trim);
    while let Some(line) = lines.next() {
        if !line.starts_with('|') {
            continue;
        }
        match cells(line)? {
            ("Code", "Name" | "Name and reference link") => {}
            _ => return Err(invalid("unexpected Microsoft table header")),
        }
        let (a, b) = cells(lines.next().unwrap_or_default())?;
        if ![a, b]
            .iter()
            .all(|s| s.len() >= 3 && s.bytes().all(|b| b == b'-'))
        {
            return Err(invalid("missing table separator"));
        }
        let before = codes.len();
        for row in lines.by_ref() {
            if row.is_empty() {
                break;
            }
            let (code, name) = cells(row)?;
            let code = parse_rule_code(code).ok_or_else(|| invalid("invalid Microsoft code"))?;
            if codes.insert(code, symbol(name)?).is_some() {
                return Err(invalid("duplicate Microsoft code in one source"));
            }
        }
        if codes.len() == before {
            return Err(invalid("empty Microsoft code table"));
        }
    }
    if codes.is_empty() {
        return Err(invalid("missing Microsoft code table"));
    }
    Ok(codes)
}

fn source(kind: Kind) -> io::Result<BTreeMap<u32, String>> {
    let text = fetch_upstream_markdown(kind.url()).map_err(io::Error::other)?;
    page(kind, &text)
}

pub(super) fn page(kind: Kind, text: &str) -> io::Result<BTreeMap<u32, String>> {
    // Fail closed on a 200 response containing only a small error page,
    // truncated Markdown or the wrong type of reference.
    let (heading, min_size, min_count) = match kind {
        Kind::BugCheck => ("## Review bug check codes", 16_384, 150),
        Kind::LiveDump => ("## Kernel live dump codes", 4_096, 20),
    };
    let mut lines = text.lines();
    if text.len() < min_size || !lines.any(|s| s.trim() == heading) {
        return Err(invalid("unexpected or undersized Microsoft page"));
    }
    // Exclude examples, especially the PowerShell and WinDbg walkthroughs.
    // A missing following section can indicate a truncated 200 response.
    let mut section = String::new();
    let mut complete = false;
    for line in lines {
        if line.trim_start().starts_with("## ") {
            complete = true;
            break;
        }
        if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
            return Err(invalid("unexpected code block in reference table"));
        }
        section.push_str(line);
        section.push('\n');
    }
    if !complete {
        return Err(invalid("truncated Microsoft reference"));
    }
    let codes = parse(&section)?;
    if codes.len() < min_count {
        return Err(invalid("undersized Microsoft code table"));
    }
    Ok(codes)
}

pub(super) fn synchronize(
    rules: &Path,
    max_new: usize,
    dry_run: bool,
    load: impl Fn(Kind) -> io::Result<BTreeMap<u32, String>>,
    date: NaiveDate,
) -> io::Result<String> {
    let db = Database::open(rules)?;
    let mut known = HashSet::new();
    for entry in &db.parsed.entries {
        let m = &entry.match_criteria;
        for (kind, hex) in [
            (Kind::BugCheck, &m.bugcheck_code),
            (Kind::LiveDump, &m.live_dump_code),
        ] {
            if let Some(code) = hex.as_deref().and_then(parse_rule_code) {
                known.insert((kind, code));
            }
        }
    }
    let mut extra = Vec::new();
    for kind in [Kind::BugCheck, Kind::LiveDump] {
        let codes = load(kind)?;
        if codes.is_empty() {
            return Err(invalid("empty source"));
        }
        for (code, name) in codes {
            if known.insert((kind, code)) {
                extra.push(kind.make(code, name, date));
            }
        }
    }
    let count = extra.len();
    if count > max_new {
        return Err(invalid(format!(
            "circuit breaker: new_count={count} exceeds --max-new {max_new}"
        )));
    }
    let (result, version) = if count == 0 {
        ("no_changes", db.parsed.db_version)
    } else {
        let revision = db.revised(&extra, date)?;
        if dry_run {
            ("dry_run", db.parsed.db_version)
        } else {
            db.commit(&revision)?;
            ("updated", revision.version)
        }
    };
    // Never put upstream text into a workflow command or step output.
    Ok(format!(
        "result={result}\nnew_count={count}\ndb_version={version}\n"
    ))
}

pub(super) fn run(
    rules: &Path,
    max_new: usize,
    dry_run: bool,
    github_output: Option<&Path>,
    stdout: &mut dyn Write,
) -> io::Result<()> {
    if let Some(path) = github_output {
        match path.symlink_metadata() {
            Ok(metadata) => {
                // Canonical paths alone do not distinguish hard links.
                if !metadata.is_file()
                    || metadata.len() == fs::metadata(rules)?.len()
                        && crate::read_file(path)? == crate::read_file(rules)?
                {
                    return Err(invalid("expected a separate output file"));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    let result = synchronize(rules, max_new, dry_run, source, crate::today())?;
    if let Some(path) = github_output {
        let mut out = OpenOptions::new().append(true).create(true).open(path)?;
        out.write_all(result.as_bytes())?;
    }
    stdout.write_all(result.as_bytes())
}
