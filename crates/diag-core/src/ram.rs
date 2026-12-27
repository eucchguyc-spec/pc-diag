//! Controller-owned RAM results. No driver, imported XML or memory
//! allocation is opened when constructing a controller or displaying a page.
use crate::{
    DiagController, DiagEvent, FileKind, TaskHandle, heavy::HeavyLease, ram_export, ram_worker,
};
use diag_model::{ImportedMemtest86Report, RamTestConfig, RamTestReport, SystemSnapshot};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::Ordering},
    time::SystemTime,
};

#[derive(Default, Debug)]
pub(crate) struct RamState {
    last: Mutex<Option<Arc<RamTestReport>>>,
    external: Mutex<Option<Arc<ImportedMemtest86Report>>>,
}

impl RamState {
    pub(crate) fn attach(&self, mut snapshot: SystemSnapshot) -> SystemSnapshot {
        snapshot.ram_test_report = self
            .last
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_deref()
            .cloned();
        snapshot.imported_memtest86 = self
            .external
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_deref()
            .cloned();
        snapshot
    }
    pub(crate) fn supplement(&self, data: &mut Arc<SystemSnapshot>) {
        let report = self.last.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let external = self
            .external
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(report) = report
            && data.ram_test_report.as_ref() != Some(&report)
        {
            Arc::make_mut(data).ram_test_report = Some(Arc::unwrap_or_clone(report));
        }
        if let Some(report) = external
            && data.imported_memtest86.as_ref() != Some(&report)
        {
            Arc::make_mut(data).imported_memtest86 = Some(Arc::unwrap_or_clone(report));
        }
    }
    pub(crate) fn import(&self, path: &Path) -> io::Result<DiagEvent> {
        let report = Arc::new(crate::memtest86_import::read_memtest86_report(path)?);
        *self.external.lock().unwrap_or_else(|e| e.into_inner()) = Some(report.clone());
        Ok(DiagEvent::ImportedMemtest86(report))
    }
}

impl DiagController {
    pub fn start_ram_test(&self, config: RamTestConfig) -> io::Result<TaskHandle> {
        config.validate()?;
        let controller = self.clone();
        let guard = HeavyLease::cpu()
            .map_err(|_| io::Error::new(io::ErrorKind::WouldBlock, "RAM:DiagnosticJobBusy"))?;
        self.start_test_job(diag_model::NavTab::Ram, "diag-ram", move |cancel, tx| {
            let _guard = guard;
            let report = ram_worker::run(&controller, config, cancel, |p| {
                if tx.len() < 4 {
                    let _ = tx.try_send(DiagEvent::RamProgress(Box::new(p)));
                }
            })?;
            let report = Arc::new(report);
            *controller
                .ram
                .last
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(report.clone());
            Ok(DiagEvent::RamReport(report))
        })
    }

    pub fn import_memtest86_report(&self, path: PathBuf) -> io::Result<TaskHandle> {
        let ram = self.ram.clone();
        TaskHandle::start("diag-ram-import", move |cancel, _| {
            if cancel.load(Ordering::Acquire) {
                return Ok(DiagEvent::Done);
            }
            ram.import(&path)
        })
    }
    pub fn pick_memtest86_report(&self) -> io::Result<TaskHandle> {
        self.choose(FileKind::MemtestXml, None)
    }
    pub fn export_ram_report(
        &self,
        report: Arc<RamTestReport>,
        html: bool,
    ) -> io::Result<TaskHandle> {
        let paths = self.paths.clone();
        TaskHandle::start("diag-ram-export", move |_, _| {
            let now = chrono::DateTime::<chrono::Utc>::from(SystemTime::now());
            let ext = if html { "html" } else { "xml" };
            let path = paths.base().join(format!(
                "data/ram/ram-{}.{ext}",
                now.format("%Y%m%dT%H%M%S%.9fZ")
            ));
            if html {
                ram_export::export_ram_report_html(&report, &path)?;
            } else {
                ram_export::export_ram_report_xml(&report, &path)?;
            }
            Ok(DiagEvent::Saved(path))
        })
    }
}
