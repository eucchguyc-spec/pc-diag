use std::collections::HashMap;

use crate::windows_target::{frame_child_pid, root_identity};
use diag_model::{BackgroundProcessPeak, SessionConfig, SessionSample, SessionThresholds};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

#[derive(Default)]
struct Engines {
    three_d: Option<f32>,
    copy: Option<f32>,
}

impl Engines {
    fn peak(&self) -> f32 {
        self.three_d
            .unwrap_or_default()
            .max(self.copy.unwrap_or_default())
    }
}

#[derive(Default)]
struct Process {
    name: String,
    cpu: Option<f32>,
    engines: Engines,
}

impl Process {
    fn peak(&self) -> f32 {
        self.cpu.unwrap_or_default().max(self.engines.peak())
    }

    fn background_priority(
        &self,
        pid: u32,
        limits: &SessionThresholds,
    ) -> (bool, f32, std::cmp::Reverse<u32>) {
        // A GPU counter below its own limit may be numerically larger than
        // a CPU overload (or vice versa). The recording retains just one
        // process, so prefer a real threshold crossing before comparing peaks.
        let over = self.cpu.is_some_and(|pct| pct >= limits.background_cpu_pct)
            || self.engines.peak() >= limits.background_gpu_pct;
        (over, self.peak(), std::cmp::Reverse(pid))
    }
}

fn strip_instance(name: &str) -> &str {
    match name.rsplit_once('#') {
        Some((base, suffix)) if suffix.parse::<u32>().is_ok() => base,
        _ => name,
    }
}

fn stem(file: &str) -> &str {
    match file.rsplit_once('.') {
        Some((base, ext)) if ext.eq_ignore_ascii_case("exe") => base,
        _ => file,
    }
}

fn same_name(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || (!a.is_ascii() && a.to_lowercase() == b.to_lowercase())
}

fn filename(file: &str) -> &str {
    file.trim().rsplit(['/', '\\']).next().unwrap_or_default()
}

/// Use the existing process-table snapshot, not window visibility: a game
/// can legitimately be minimized or on another desktop before recording.
pub(crate) fn verify_selection(
    pid: Option<u32>,
    expected: Option<&str>,
    snapshot: impl FnOnce() -> Option<HashMap<u32, String>>,
) -> std::io::Result<()> {
    let (Some(pid), Some(exe)) = (pid, expected) else {
        return Ok(());
    };
    let expected = filename(exe);
    let unknown = || std::io::Error::other(format!("Target:Unverified:PID={pid}"));
    if expected.is_empty() {
        return Err(unknown());
    }
    let names = snapshot().ok_or_else(unknown)?;
    let actual = names.get(&pid).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("Target:Missing:PID={pid}"),
        )
    })?;
    if actual.is_empty() {
        return Err(unknown());
    }
    if !same_name(filename(actual), expected) {
        return Err(std::io::Error::other(format!("Target:Reused:PID={pid}")));
    }
    Ok(())
}

pub(super) enum Target {
    Pid(u32),
    Selected(u32, String),
    Exe(String),
    Foreground,
}

impl Target {
    pub(super) fn selected(config: &SessionConfig, expected_exe: Option<&str>) -> Self {
        if let (Some(pid), Some(exe)) = (config.target_pid, expected_exe) {
            return Self::Selected(pid, filename(exe).to_owned());
        }
        Self::new(config)
    }

    pub(super) fn new(config: &SessionConfig) -> Self {
        if let Some(pid) = config.target_pid {
            Self::Pid(pid)
        } else if let Some(file) = &config.target_exe {
            let name = file.trim().rsplit(['/', '\\']).next().unwrap_or_default();
            Self::Exe(stem(name).to_owned())
        } else {
            Self::Foreground
        }
    }

    fn matches(&self, pid: u32, name: &str, foreground: Option<u32>) -> bool {
        match self {
            Self::Pid(wanted) => pid == *wanted,
            // PDH names omit ".exe"; fallback process snapshots include it.
            Self::Selected(wanted, expected) => {
                pid == *wanted && (same_name(name, expected) || same_name(name, stem(expected)))
            }
            Self::Exe(wanted) => same_name(stem(name), wanted),
            Self::Foreground => foreground == Some(pid),
        }
    }
}

#[derive(Default)]
pub(super) struct Activity {
    pub(super) ids: HashMap<String, u32>,
    processes: HashMap<u32, Process>,
}

impl Activity {
    pub(super) fn identify(&mut self, instance: &str, value: f64) {
        if !(1.0..=f64::from(u32::MAX)).contains(&value) || value.fract() != 0.0 {
            return;
        }
        let pid = value as u32;
        self.processes.entry(pid).or_default().name = strip_instance(instance).to_owned();
        // Exact PDH suffixes distinguish e.g. chrome#1 from chrome#10. Never
        // assign an ambiguous CPU rate to either PID if a provider omits them.
        self.ids
            .entry(instance.to_owned())
            .and_modify(|id| *id = 0)
            .or_insert(pid);
    }

    pub(super) fn cpu(
        &mut self,
        previous: &HashMap<String, u32>,
        logical_cpus: u32,
        instance: &str,
        time: f64,
    ) {
        let Some(&pid) = self.ids.get(instance) else {
            return;
        };
        // PDH instance indices are recycled when sibling processes exit. A delta
        // spanning a change of PID would describe two different processes.
        if logical_cpus != 0
            && previous.get(instance) == Some(&pid)
            && let Some(process) = self.processes.get_mut(&pid)
        {
            process.cpu = Some((time / f64::from(logical_cpus)).min(100.) as f32);
        }
    }

    pub(super) fn engine(&mut self, instance: &str, pct: f64) {
        let Some((prefix, rest)) = instance.split_once('_') else {
            return;
        };
        let Some((id, description)) = rest.split_once('_') else {
            return;
        };
        if !prefix.eq_ignore_ascii_case("pid") {
            return;
        }
        let Ok(pid) = id.parse::<u32>() else { return };
        let Some(process) = self.processes.get_mut(&pid) else {
            return;
        };
        let mut end = description.rsplit('_');
        let Some(kind) = end.next() else { return };
        if !end
            .next()
            .is_some_and(|key| key.eq_ignore_ascii_case("engtype"))
        {
            return;
        }
        let metric = if kind.eq_ignore_ascii_case("3D") {
            &mut process.engines.three_d
        } else if kind.eq_ignore_ascii_case("Copy") {
            &mut process.engines.copy
        } else {
            return;
        };
        *metric = Some((metric.unwrap_or_default() + pct as f32).min(100.));
    }

    // A nonempty PDH inventory can still omit the game or shorten its instance
    // name. Recover the selected PID before the engine counters and ETW filter
    // consume this tick. Never borrow another process's CPU rate or PID.
    pub(super) fn snapshot_if_needed(
        &mut self,
        target: &Target,
        reasons: &mut Vec<String>,
        snapshot: impl FnOnce() -> Option<HashMap<u32, String>>,
    ) {
        let all = self.processes.is_empty();
        if !all {
            let (Target::Pid(pid) | Target::Selected(pid, _)) = target else {
                return;
            };
            if self
                .processes
                .get(pid)
                .is_some_and(|p| target.matches(*pid, &p.name, None))
            {
                return;
            }
        }
        let Some(names) = snapshot().filter(|names| !names.is_empty()) else {
            super::note(reasons, "Process snapshot unavailable");
            return;
        };
        for (pid, name) in names {
            if !all && !target.matches(pid, &name, None) {
                continue;
            }
            // Toolhelp has the actual file name, so apply the same exact
            // image check as verify_selection, not PDH's suffix tolerance.
            if let Target::Selected(wanted, expected) = target
                && pid == *wanted
                && !same_name(filename(&name), expected)
            {
                continue;
            }
            self.processes.entry(pid).or_default().name = name;
        }
    }

    pub(super) fn foreground_pid(&self) -> Option<u32> {
        // SAFETY: borrowed top-level handle, rechecked before looking up a process.
        let hwnd = unsafe { GetForegroundWindow() };
        let pid = root_identity(hwnd)?;
        self.content_pid(pid, || frame_child_pid(hwnd, pid))
    }

    fn content_pid(&self, pid: u32, child: impl FnOnce() -> Option<u32>) -> Option<u32> {
        // Use existing PDH process names, only visiting children of UWP frames.
        if self
            .processes
            .get(&pid)
            .is_some_and(|p| same_name(stem(&p.name), "ApplicationFrameHost"))
        {
            child()
        } else {
            Some(pid)
        }
    }

    pub(super) fn populate(
        &self,
        sample: &mut SessionSample,
        target: &Target,
        foreground: Option<u32>,
        own_pid: u32,
        limits: &SessionThresholds,
    ) -> Option<BackgroundProcessPeak> {
        let mut matched: Option<(u32, &Process)> = None;
        let mut background: Option<(u32, &Process)> = None;
        // Without a foreground PID, the winning ETW stream may turn out
        // to be the busiest process. Only then do we need a second choice.
        let fallback = matches!(target, Target::Foreground) && foreground.is_none();
        let mut runner_up: Option<(u32, &Process)> = None;
        for (&pid, process) in &self.processes {
            if target.matches(pid, &process.name, foreground) {
                let priority = |id, p: &Process| {
                    (
                        Some(id) == foreground,
                        p.engines.peak(),
                        p.cpu.unwrap_or_default(),
                        std::cmp::Reverse(id),
                    )
                };
                if matched.is_none_or(|(id, p)| priority(pid, process) > priority(id, p)) {
                    matched = Some((pid, process));
                }
                continue;
            }
            if matches!(pid, 0 | 4)
                || pid == own_pid
                || matches!(target, Target::Selected(id, _) if *id == pid)
                || ["Idle", "_Total", "System", "pc-diag", "diag-cli", "diag-ui"]
                    .iter()
                    .any(|name| same_name(stem(&process.name), name))
                || process.peak() == 0.
            {
                continue;
            }
            let beats = |(id, p): (u32, &Process)| {
                process.background_priority(pid, limits) > p.background_priority(id, limits)
            };
            if background.is_none_or(beats) {
                runner_up = background.replace((pid, process));
            } else if fallback && runner_up.is_none_or(beats) {
                runner_up = Some((pid, process));
            }
        }
        sample.target_pid = match target {
            Target::Foreground => foreground,
            _ => matched.map(|(pid, _)| pid),
        };
        sample.target_missing = !matches!(target, Target::Foreground) && matched.is_none();
        sample.gpu_3d_pct = matched.and_then(|(_, p)| p.engines.three_d);
        sample.gpu_copy_pct = matched.and_then(|(_, p)| p.engines.copy);
        let peak = |(pid, p): (u32, &Process)| BackgroundProcessPeak {
            pid,
            name: p.name.clone(),
            cpu_pct: p.cpu.unwrap_or_default(),
            gpu_pct: p.engines.peak(),
            cpu_available: p.cpu.is_some(),
            gpu_available: p.engines.three_d.is_some() || p.engines.copy.is_some(),
        };
        sample.top_background_process = background.map(peak);
        runner_up.filter(|_| fallback).map(peak)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreground_follows_the_hosted_game_without_an_extra_process_scan() {
        let mut data = Activity::default();
        data.identify("ApplicationFrameHost#1", 44.);
        data.identify("Game", 45.);
        assert_eq!(data.content_pid(44, || Some(45)), Some(45));
        assert_eq!(data.content_pid(44, || None), None);
        assert_eq!(data.content_pid(45, || panic!("ordinary app")), Some(45));
    }
}
