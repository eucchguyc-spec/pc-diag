//! One scheduler per desktop controller. Short-lived CLI commands can consult
//! the signed cache without starting a network worker.
use crate::{DiagController, DiagEvent, PortablePaths, TaskHandle, preferences};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use diag_model::{KnownErrorsIndex, KnownErrorsStatus, UpdateConfig, builtin_known_errors_index};
use diag_updater::rules_updater::{self, RulesUpdateOutcome};
use std::time::SystemTime;
use std::{
    io,
    sync::{
        Arc, Mutex, MutexGuard, RwLock,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|err| err.into_inner())
}

fn interval(minutes: u64, failures: u8) -> Duration {
    let mins = match failures {
        1 => 5,
        2 => 15,
        3 => 60,
        _ => minutes.max(30),
    };
    Duration::from_secs(mins.saturating_mul(60))
}

// Do not stringify arbitrary errors here. In particular, I/O failures may
// contain file paths or URLs, and a server response is untrusted data.
fn failure_code(error: &diag_updater::Error) -> String {
    use diag_updater::Error;
    if let Some(code) = error.network_code() {
        return code.to_owned();
    }
    match error {
        Error::Http(status) => return format!("UpdateHTTP {status}"),
        Error::Signature => "UpdateSignatureInvalid",
        Error::Hash => "UpdateAssetHashMismatch",
        Error::Size => "UpdateAssetSizeMismatch",
        Error::Manifest | Error::Rules(_) => "UpdateManifestInvalid",
        Error::Version => "UpdateVersionInvalid",
        Error::Url => "UpdateUrlNotAllowed",
        Error::NoKey => "UpdatePublicKeyNotBound",
        _ => "RulesCheckFailed",
    }
    .to_owned()
}

#[derive(Debug)]
struct Shared {
    index: Arc<RwLock<KnownErrorsIndex>>,
    status: Mutex<KnownErrorsStatus>,
    listeners: Mutex<Vec<Sender<DiagEvent>>>,
    stopping: AtomicBool,
    pending: AtomicU8,
    checking: AtomicBool,
}
impl Shared {
    fn new(config: &UpdateConfig) -> Self {
        let index = builtin_known_errors_index().clone();
        let status = KnownErrorsStatus {
            db_version: index.db_version(),
            entry_count: index.len(),
            source: "builtin".into(),
            auto_update_enabled: config.rules_enabled && config.rules_auto_update,
            last_outcome: if config.rules_enabled {
                "idle"
            } else {
                "disabled"
            }
            .into(),
            ..Default::default()
        };
        Self {
            index: Arc::new(RwLock::new(index)),
            status: Mutex::new(status),
            listeners: Mutex::default(),
            stopping: false.into(),
            pending: 0.into(),
            checking: false.into(),
        }
    }
    fn install(&self, index: KnownErrorsIndex, source: &str, automatic: bool) -> bool {
        let db_version = index.db_version();
        let entry_count = index.len();
        let previous = {
            let mut guard = self.index.write().unwrap_or_else(|e| e.into_inner());
            if self.stopping.load(Ordering::Acquire) || db_version <= guard.db_version() {
                return false;
            }
            std::mem::replace(&mut *guard, index)
        };
        drop(previous);
        {
            let mut status = lock(&self.status);
            status.db_version = db_version;
            status.entry_count = entry_count;
            status.source = source.to_owned();
            status.last_error = None;
            if source == "cache" {
                status.last_outcome = "cached".into();
            } else {
                status.last_updated_at_utc = Some(SystemTime::now().into());
                status.last_outcome = if automatic { "auto_updated" } else { "updated" }.into();
            }
        }
        lock(&self.listeners).retain(|tx| {
            tx.send(DiagEvent::KnownErrorsDbUpdated {
                db_version,
                entry_count,
                source: source.into(),
            })
            .is_ok()
        });
        true
    }
    fn load_cache(&self, config: &UpdateConfig, paths: &PortablePaths) -> Option<String> {
        let current = lock(&self.status).db_version;
        let (db, tag) = rules_updater::load_cached_rules_db(config, paths.base(), current)?;
        self.install(KnownErrorsIndex::new(db), "cache", false)
            .then_some(tag)
            .flatten()
    }
}

#[derive(Debug)]
pub(crate) struct RulesScheduler {
    shared: Arc<Shared>,
    wake: Sender<()>,
    rx: Receiver<()>,
    worker: Mutex<Option<JoinHandle<()>>>,
    cached: Arc<std::sync::OnceLock<Option<String>>>,
}

impl RulesScheduler {
    fn new(config: &UpdateConfig) -> Self {
        let (wake, rx) = crossbeam_channel::bounded(1);
        Self {
            shared: Arc::new(Shared::new(config)),
            wake,
            rx,
            worker: Mutex::default(),
            cached: Default::default(),
        }
    }
    fn signal_stop(&self) {
        self.shared.stopping.store(true, Ordering::Release);
        let _ = self.wake.try_send(());
    }
    fn start(&self, config: &UpdateConfig, paths: &PortablePaths) -> io::Result<()> {
        let mut guard = lock(&self.worker);
        if self.shared.stopping.load(Ordering::Acquire) {
            return Err(io::Error::other("RulesStopped"));
        }
        if guard.is_some() || !config.rules_enabled {
            return Ok(());
        }
        let shared = Arc::clone(&self.shared);
        let (rx, config, paths) = (self.rx.clone(), config.clone(), paths.clone());
        let cached = self.cached.clone();
        *guard = Some(
            thread::Builder::new()
                .name("diag-rules".into())
                .spawn(move || {
                    let tag = cached
                        .get_or_init(|| shared.load_cache(&config, &paths))
                        .clone();
                    run(&shared, &rx, &config, tag, |current, etag, stop| {
                        rules_updater::poll_rules_db(&config, paths.base(), current, etag, stop)
                    });
                })?,
        );
        Ok(())
    }
}
impl Drop for RulesScheduler {
    fn drop(&mut self) {
        self.signal_stop();
        if let Some(worker) = lock(&self.worker).take() {
            let _ = worker.join();
        }
    }
}

fn run(
    shared: &Shared,
    rx: &Receiver<()>,
    config: &UpdateConfig,
    mut tag: Option<String>,
    mut fetch: impl FnMut(
        u64,
        &mut Option<String>,
        &AtomicBool,
    ) -> diag_updater::Result<RulesUpdateOutcome>,
) {
    let mut failures = 0u8;
    let startup = Duration::from_secs(config.rules_startup_delay_secs);
    let mut delay = startup;
    loop {
        if shared.stopping.load(Ordering::Acquire) {
            break;
        }
        let automatic = lock(&shared.status).auto_update_enabled;
        let signal = if automatic {
            rx.recv_timeout(delay)
        } else {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        if shared.stopping.load(Ordering::Acquire) || signal == Err(RecvTimeoutError::Disconnected)
        {
            break;
        }
        let request = shared.pending.swap(0, Ordering::AcqRel);
        let manual = request == 2;
        if !manual
            && ((signal.is_ok() && request == 0) || !lock(&shared.status).auto_update_enabled)
        {
            delay = startup;
            failures = 0;
            continue;
        }
        shared.checking.store(true, Ordering::Release);
        let current = lock(&shared.status).db_version;
        let result = fetch(current, &mut tag, &shared.stopping);
        if shared.stopping.load(Ordering::Acquire) {
            break;
        }
        lock(&shared.status).last_checked_at_utc = Some(SystemTime::now().into());
        let error = result.as_ref().err().map(failure_code);
        let failed = error.is_some();
        let outcome = match result {
            Ok(RulesUpdateOutcome::Updated {
                db,
                etag,
                persisted_to_disk,
                ..
            }) => {
                let source = if persisted_to_disk { "disk" } else { "memory" };
                let index = KnownErrorsIndex::new(db);
                if shared.install(index, source, !manual) {
                    tag = etag;
                    None
                } else {
                    Some("unchanged")
                }
            }
            Ok(RulesUpdateOutcome::NotModified) => Some("not_modified"),
            Ok(RulesUpdateOutcome::UpToDate) => Some("up_to_date"),
            Ok(RulesUpdateOutcome::SkippedIncompatible { .. }) => Some("incompatible"),
            Err(_) => Some("failed"),
        };
        if let Some(outcome) = outcome {
            let mut status = lock(&shared.status);
            status.last_outcome = outcome.into();
            status.last_error = error;
        }
        failures = if failed {
            failures.saturating_add(1)
        } else {
            0
        };
        delay = interval(config.rules_check_interval_mins, failures);
        shared.checking.store(false, Ordering::Release);
    }
    shared.checking.store(false, Ordering::Release);
}

impl DiagController {
    fn rules(&self) -> &RulesScheduler {
        self.rules
            .get_or_init(|| RulesScheduler::new(&self.config.update))
    }
    /// Subscribe before starting the desktop worker to observe even an immediate cache hit.
    pub fn rules_events(&self) -> Receiver<DiagEvent> {
        let (tx, rx) = crossbeam_channel::unbounded();
        lock(&self.rules().shared.listeners).push(tx);
        rx
    }
    pub fn start_rules_scheduler(&self) -> io::Result<()> {
        self.rules().start(&self.config.update, &self.paths)
    }
    pub fn stop_rules_scheduler(&self) {
        if let Some(rules) = self.rules.get() {
            rules.signal_stop();
        }
    }
    pub fn rules_scheduler_finished(&self) -> bool {
        self.rules
            .get()
            .is_none_or(|r| lock(&r.worker).as_ref().is_none_or(JoinHandle::is_finished))
    }
    pub fn known_errors(&self) -> Arc<RwLock<KnownErrorsIndex>> {
        let r = self.rules();
        if self.config.update.rules_enabled && lock(&r.worker).is_none() {
            r.cached
                .get_or_init(|| r.shared.load_cache(&self.config.update, &self.paths));
        }
        Arc::clone(&r.shared.index)
    }
    /// Retain one immutable database version without holding a read lock.
    pub fn known_errors_snapshot(&self) -> KnownErrorsIndex {
        self.known_errors()
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub fn rules_status(&self) -> KnownErrorsStatus {
        lock(&self.rules().shared.status).clone()
    }
    pub fn rules_checking(&self) -> bool {
        let shared = &self.rules().shared;
        shared.checking.load(Ordering::Acquire) || shared.pending.load(Ordering::Acquire) != 0
    }
    pub fn check_rules_db_update(&self, manual: bool) -> io::Result<()> {
        if !self.config.update.rules_enabled {
            return Err(io::Error::other("RulesDisabled"));
        }
        if !manual && !self.rules_status().auto_update_enabled {
            return Ok(());
        }
        self.start_rules_scheduler()?;
        let r = self.rules();
        if !self.rules_checking() {
            r.shared
                .pending
                .fetch_max(if manual { 2 } else { 1 }, Ordering::AcqRel);
            let _ = r.wake.try_send(());
        }
        Ok(())
    }
    pub fn set_rules_auto_update(&self, enabled: bool) -> io::Result<()> {
        if !self.config.update.rules_enabled {
            return Err(io::Error::other("RulesDisabled"));
        }
        let guard = preferences::writer();
        preferences::save_update_field(&guard, &self.paths, "rules_auto_update", enabled)?;
        let r = self.rules();
        lock(&r.shared.status).auto_update_enabled = enabled;
        let _ = r.wake.try_send(());
        Ok(())
    }
    pub fn save_rules_auto_update(&self, enabled: bool) -> io::Result<TaskHandle> {
        let ctrl = self.clone();
        TaskHandle::start("diag-rules-toggle", move |_, _| {
            ctrl.set_rules_auto_update(enabled)?;
            Ok(DiagEvent::Done)
        })
    }
}

#[cfg(test)]
mod tests;
