//! Map logical fields, not positions. Both text children and attributes occur
//! in report exports. Keep test/slot/error row data out of the global summary.
use super::{ImportedMemtest86Report, invalid, io};
use std::{collections::VecDeque, time::SystemTime};

const MAX_ROWS: usize = 256;
const MAX_ERRORS: usize = 100;

fn key(raw: &str) -> String {
    raw.rsplit(':')
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .take(80)
        .collect()
}
fn clean(s: &str) -> String {
    s.trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(512)
        .collect()
}

#[derive(Default)]
pub(super) struct Element {
    tag: String,
    pub text: String,
    data: Vec<(String, String)>,
}
impl Element {
    pub fn new(name: &str) -> Self {
        Self {
            tag: key(name),
            ..Self::default()
        }
    }
    pub fn add(&mut self, name: &str, text: &str) {
        if self.data.len() < 64 && !text.trim().is_empty() {
            self.data.push((key(name), clean(text)));
        }
    }
    fn get(&self, aliases: &[&str]) -> Option<&str> {
        aliases.iter().find_map(|name| {
            self.data
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.as_str())
        })
    }
    fn value(&self) -> &str {
        self.get(&["value", "val"])
            .unwrap_or_else(|| self.text.trim())
    }
    fn label(&self) -> &str {
        if matches!(
            self.tag.as_str(),
            "field" | "item" | "property" | "entry" | "metric" | "parameter" | "stat"
        ) {
            self.get(&["key", "name", "label"]).unwrap_or(&self.tag)
        } else {
            &self.tag
        }
    }
}

#[derive(Default)]
pub(super) struct Report {
    data: ImportedMemtest86Report,
    samples: VecDeque<String>,
    branded: bool,
    result_message: bool,
    reject: bool,
}

fn number(s: &str) -> Option<u64> {
    let v = s.trim();
    if let Some(hex) = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).ok()
    } else {
        v.parse().ok()
    }
}

fn is_record(tag: &str, parent: &str) -> bool {
    (matches!(tag, "entry" | "sample" | "item")
        && matches!(
            parent,
            "errorlog" | "recenterrors" | "recenterrorsamples" | "errorsamples" | "lasterrors"
        ))
        || (tag == "testresult"
            && matches!(
                parent,
                "tests" | "testlist" | "alltests" | "pertesterrors" | "testresults"
            ))
        || matches!(
            tag,
            "test"
                | "teststat"
                | "testcase"
                | "testinfo"
                | "testentry"
                | "testerror"
                | "testresultsentry"
                | "testsummaryentry"
                | "dimm"
                | "failingdimm"
                | "failedmodule"
                | "faileddimm"
                | "module"
                | "slot"
                | "memorymodule"
                | "slotchiperr"
                | "error"
                | "err"
                | "errorentry"
                | "errorrecord"
                | "errorsample"
                | "memoryerror"
                | "logentry"
                | "warning"
                | "warningentry"
        )
}

const COUNT: &[&str] = &[
    "errors",
    "errorcount",
    "numerrors",
    "totalerrors",
    "errorsfound",
    "errcount",
    "count",
];
const ID: &[&str] = &[
    "testno",
    "testnumber",
    "testid",
    "testnum",
    "number",
    "id",
    "index",
    "test",
    "testname",
    "name",
];
const SLOT: &[&str] = &[
    "devicelocator",
    "dimmname",
    "dimm",
    "locator",
    "slot",
    "slotname",
    "module",
    "name",
    "id",
    "index",
    "label",
];

impl Report {
    pub fn finish(mut self, source: &str) -> io::Result<ImportedMemtest86Report> {
        if self.reject || (!self.branded && !self.result_message) {
            return Err(invalid());
        }
        self.data.source_filename = clean(source.rsplit(['/', '\\']).next().unwrap_or_default());
        self.data.imported_at_utc = SystemTime::now().into();
        self.data.recent_error_samples = self.samples.into_iter().collect();
        Ok(self.data)
    }

    fn application(&mut self, name: &str) {
        let norm = key(name);
        if norm.contains("memtest86") || norm.starts_with("mt86") {
            self.branded = true;
            if self.data.edition.is_none() {
                let words = name.split(|c: char| !c.is_ascii_alphanumeric());
                if let Some(edition) = words.into_iter().find(|s| {
                    matches!(
                        key(s).as_str(),
                        "free" | "pro" | "site" | "enterprise" | "manufacturer"
                    )
                }) {
                    self.data.edition = Some(edition.to_owned())
                }
            }
        } else if !norm.is_empty() {
            self.reject = true
        }
    }

    fn scalar(&mut self, k: &str, v: &str, parent: &str) {
        let v = v.trim();
        if v.is_empty() {
            return;
        }
        let app = matches!(
            parent,
            "app" | "application" | "program" | "tool" | "software" | "product"
        );
        let errors = matches!(
            parent,
            "errors" | "errorstats" | "errorsummary" | "errorinfo" | "errorcounts"
        );
        let ecc = matches!(parent, "ecc" | "eccerrors" | "eccstats" | "eccsummary");
        let d = &mut self.data;
        match k {
            "messagetype" | "msgtype" => match key(v).as_str() {
                "testresult" | "testresults" => self.result_message = true,
                "connect" | "status" => self.reject = true,
                _ => {}
            },
            "type" if matches!(parent, "message" | "header" | "pmpmessage" | "msg") => {
                self.scalar("messagetype", v, parent)
            }
            "appname" | "applicationname" | "programname" | "toolname" | "app" | "application" => {
                self.application(v)
            }
            "name" if app => self.application(v),
            "appversion" | "applicationversion" | "programversion" | "toolversion"
            | "memtest86version" | "appver" | "versionstring" => d.tool_version = Some(clean(v)),
            "version"
                if app
                    || matches!(
                        parent,
                        "header"
                            | "memtest86"
                            | "memtest86report"
                            | "mt86"
                            | "mt86report"
                            | "report"
                    ) =>
            {
                d.tool_version.get_or_insert_with(|| clean(v));
            }
            "edition" | "appedition" | "applicationedition" | "productedition" | "license"
            | "licensetype" => d.edition = Some(clean(v)),
            "status" | "result" | "resultstatus" | "testresult" | "teststatus"
            | "overallresult" | "overallstatus" | "testresultstatus" => {
                if !matches!(
                    parent,
                    "ecc" | "eccerrors" | "eccstats" | "errors" | "warnings" | "hardware"
                ) {
                    d.result_status = Some(clean(v))
                }
            }
            "passed" if matches!(parent, "summary" | "result" | "testresult") => {
                if let Some(s) = match key(v).as_str() {
                    "true" | "1" | "yes" => Some("PASS"),
                    "false" | "0" | "no" => Some("FAIL"),
                    _ => None,
                } {
                    d.result_status.get_or_insert_with(|| s.to_owned());
                }
            }
            "passescompleted" | "completedpasses" | "numpassescompleted" | "numcompletedpasses"
            | "passes" | "passcount" | "passescomplete"
                if !matches!(
                    parent,
                    "settings" | "configuration" | "config" | "testconfig"
                ) =>
            {
                if let Some(n) =
                    number(v.split('/').next().unwrap_or(v)).and_then(|n| n.try_into().ok())
                {
                    if matches!(k, "passes" | "passcount") {
                        d.passes_completed.get_or_insert(n);
                    } else {
                        d.passes_completed = Some(n)
                    }
                }
            }
            // V12 records the size of an optionally truncated error log as
            // well as the independent total. Explicit totals take priority.
            "count" if errors && d.total_errors.is_none() => d.total_errors = number(v),
            "total" if errors => self.scalar("totalerrors", v, parent),
            "totalerrors" | "totalerrorcount" | "errors" | "numerrors" | "errorcount"
            | "numtotalerrors" | "errortotal" | "errorstotal" | "errorsfound"
                if !ecc =>
            {
                if let Some(n) = number(v) {
                    if matches!(k, "errors" | "errorcount") {
                        d.total_errors.get_or_insert(n);
                    } else {
                        d.total_errors = Some(n)
                    }
                }
            }
            "corrected" | "correctable" if ecc => self.scalar("ecccorrected", v, parent),
            "uncorrected" | "uncorrectable" if ecc => self.scalar("eccuncorrected", v, parent),
            "ecccorrected"
            | "correctedeccerrors"
            | "correctableeccerrors"
            | "numcorreccerrors"
            | "ecccorrectederrors"
            | "numcorrectedeccerrors"
            | "ecccorrectedcount"
            | "ecccorrectable" => {
                if let Some(n) = number(v) {
                    d.ecc_corrected = Some(n)
                }
            }
            "eccuncorrected"
            | "uncorrectedeccerrors"
            | "uncorrectableeccerrors"
            | "numuncorreccerrors"
            | "eccuncorrectederrors"
            | "numuncorrectedeccerrors"
            | "eccuncorrectedcount"
            | "eccuncorrectable" => {
                if let Some(n) = number(v) {
                    d.ecc_uncorrected = Some(n)
                }
            }
            "bitsinerrormaskhex" | "bitsinerrormask" | "bitsinerror" | "errorbits"
            | "bitserror" | "errormask" | "errorbitmask" | "biterrormask" => {
                d.bits_in_error_mask_hex = Some(clean(v))
            }
            "lowesterroraddress"
            | "lowesterroraddr"
            | "minerroraddr"
            | "minerroraddress"
            | "lowestaddressinerror"
            | "lowerroraddr" => d.lowest_error_addr = Some(clean(v)),
            "highesterroraddress"
            | "highesterroraddr"
            | "maxerroraddr"
            | "maxerroraddress"
            | "highestaddressinerror"
            | "higherroraddr" => d.highest_error_addr = Some(clean(v)),
            "failingdimms" | "faileddimms" => {
                for item in v.split([',', ';']) {
                    self.dimm(item)
                }
            }
            _ => {}
        }
    }

    fn dimm(&mut self, v: &str) {
        let v = clean(v);
        let dimms = &mut self.data.failing_dimms;
        if !v.is_empty()
            && v != "-1"
            && !matches!(key(&v).as_str(), "none" | "unknown" | "na")
            && dimms.len() < MAX_ROWS
            && !dimms.contains(&v)
        {
            dimms.push(v)
        }
    }

    fn row(&mut self, node: &Element, parent: &str) {
        let count = node.get(COUNT).and_then(number);
        match node.tag.as_str() {
            "warning" | "warningentry" => (),
            "dimm" | "faileddimm" | "failingdimm" | "failedmodule" | "module" | "memorymodule"
            | "slot" | "slotchiperr" => {
                let failed = matches!(
                    parent,
                    "failingdimms"
                        | "faileddimms"
                        | "failingmodules"
                        | "failedmodules"
                        | "dimmerrors"
                ) || matches!(
                    node.tag.as_str(),
                    "failingdimm" | "faileddimm" | "failedmodule"
                ) || node
                    .get(&["status", "result", "failed"])
                    .is_some_and(|s| matches!(key(s).as_str(), "failed" | "fail" | "true"))
                    || count.is_some_and(|n| n > 0);
                if failed && count != Some(0) {
                    self.dimm(node.get(SLOT).unwrap_or(node.value()));
                }
            }
            "error" | "err" | "errorentry" | "errorrecord" | "errorsample" | "memoryerror"
            | "logentry" | "entry" | "sample" | "item" => {
                if node.tag == "logentry"
                    && !node
                        .get(&["type", "level", "severity"])
                        .is_some_and(|s| key(s).contains("error"))
                {
                    return;
                }
                if let Some(slot) = node.get(&["dimm", "slot", "module", "devicelocator"]) {
                    self.dimm(slot);
                }
                let mut parts = vec![];
                for (label, names) in [
                    ("Pass", &["pass", "passno", "passnum", "passnumber"][..]),
                    ("Test", &["test", "testno", "testid", "testnumber"][..]),
                    ("CPU", &["cpu", "cpuno", "cpuid", "processor", "core"][..]),
                    (
                        "Address",
                        &[
                            "address",
                            "addr",
                            "erroraddress",
                            "erroraddr",
                            "failingaddress",
                        ][..],
                    ),
                    (
                        "Expected",
                        &["expected", "expectedvalue", "expecteddata", "good"][..],
                    ),
                    (
                        "Actual",
                        &["actual", "actualvalue", "actualdata", "bad", "read"][..],
                    ),
                    ("DIMM", &["dimm", "slot", "module", "devicelocator"][..]),
                    (
                        "Message",
                        &["message", "description", "details", "text"][..],
                    ),
                ] {
                    if let Some(v) = node.get(names) {
                        parts.push(format!("{label} {v}"))
                    }
                }
                if !node.value().is_empty() {
                    parts.push(clean(node.value()));
                }
                if !parts.is_empty() {
                    if self.samples.len() == MAX_ERRORS {
                        self.samples.pop_front();
                    }
                    self.samples.push_back(clean(&parts.join(" · ")));
                }
            }
            _ => {
                if let (Some(id), Some(n)) = (node.get(ID), count.or_else(|| number(node.value())))
                    && self.data.per_test_errors.len() < MAX_ROWS
                {
                    self.data.per_test_errors.insert(clean(id), n);
                }
            }
        }
    }

    pub fn consume(&mut self, node: Element, parents: &mut [Element]) {
        let tag = node.tag.as_str();
        if parents.is_empty() {
            if matches!(
                tag,
                "memtest86"
                    | "memtest86report"
                    | "memtest86results"
                    | "memtest86testresult"
                    | "mt86report"
                    | "mt86"
            ) {
                self.branded = true;
            }
            if matches!(tag, "testresult" | "testresults") {
                self.result_message = true;
            }
        }

        // In a per-test row, <Errors> is scoped to the test, never the host.
        // A nested <Test> inside an error sample is also just a field.
        let ancestor = (0..parents.len()).rev().find(|&i| {
            is_record(
                &parents[i].tag,
                if i == 0 { "" } else { &parents[i - 1].tag },
            )
        });
        if let Some(i) = ancestor
            && !matches!(
                tag,
                "error" | "errorrecord" | "errorentry" | "errorsample" | "memoryerror"
            )
        {
            let p = &mut parents[i];
            p.add(node.label(), node.value());
            if let Some(n) = node.get(COUNT) {
                p.add("errors", n);
            }
            return;
        }
        let parent = parents.last().map(|p| p.tag.as_str()).unwrap_or("");
        if is_record(tag, parent) {
            self.row(&node, parent);
            return;
        }
        if matches!(
            tag,
            "system" | "systeminfo" | "systeminformation" | "hardware" | "bios" | "spd" | "cpu"
        ) || parents.iter().any(|p| {
            matches!(
                p.tag.as_str(),
                "system"
                    | "systeminfo"
                    | "systeminformation"
                    | "hardware"
                    | "bios"
                    | "spd"
                    | "cpu"
                    | "warnings"
                    | "warninglog"
            )
        }) {
            return;
        }
        self.scalar(&key(node.label()), node.value(), parent);
        for (k, v) in &node.data {
            self.scalar(k, v, tag);
        }
    }
}
