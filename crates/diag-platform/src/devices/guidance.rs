//! Local service notes. Device Manager's problem number is the observation.
//! Causes are possible explanations only, never inferred failures.
use crate::system::devices::problem_symbol;
use windows::Win32::Devices::DeviceAndDriverInstallation::CM_PROB;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProblemGuidance {
    pub code_name: &'static str,
    pub spec: &'static str,
    pub causes: &'static [&'static str],
    pub check: &'static str,
}

pub fn lookup_cm_problem_guidance(code: u32, is_usb: bool) -> ProblemGuidance {
    // Preserve the existing borrowed API. The strings themselves are owned by
    // the immutable baseline. Build slices of references just once.
    static CAUSES: std::sync::LazyLock<std::collections::HashMap<&str, Vec<&str>>> =
        std::sync::LazyLock::new(|| {
            diag_model::builtin_known_errors_index()
                .entries()
                .iter()
                .filter(|rule| {
                    let m = &rule.match_criteria;
                    m.cm_prob_code.is_some() || m.vid_pid_prefix.is_some()
                })
                .map(|rule| {
                    (
                        rule.id.as_str(),
                        rule.causes.iter().map(String::as_str).collect(),
                    )
                })
                .collect()
        });
    let code_name = problem_symbol(CM_PROB(code));
    if let Some(rule) = diag_model::builtin_known_errors_index().find_cm_problem(code, is_usb) {
        return ProblemGuidance {
            code_name,
            spec: &rule.spec,
            causes: &CAUSES[rule.id.as_str()],
            check: &rule.check,
        };
    }
    ProblemGuidance {
        code_name,
        spec: "Configuration Manager reported a device problem",
        causes: &["裝置設定、驅動程式或硬件狀態異常"],
        check: "核對裝置內容的一般、事件及驅動程式分頁，對照安裝記錄。",
    }
}
