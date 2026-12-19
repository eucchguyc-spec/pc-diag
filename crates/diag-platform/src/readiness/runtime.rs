//! One point-in-time observation. Process images are compared by basename
//! only. No target process is opened and no PID, path or command line is kept.
use super::{Probe, ValorantRuntimeEvidence, services};
use windows::{
    Win32::{
        Foundation::ERROR_NO_MORE_FILES,
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
    },
    core::{Error, Owned},
};

#[derive(Default)]
struct Processes {
    client: bool,
    launcher: bool,
    game: bool,
}

impl Processes {
    fn observe(&mut self, file: &str) {
        self.client |= file.eq_ignore_ascii_case("RiotClientServices.exe");
        self.launcher |= file.eq_ignore_ascii_case("VALORANT.exe");
        self.game |= file.eq_ignore_ascii_case("VALORANT-Win64-Shipping.exe");
    }
}

fn processes() -> Probe<Processes> {
    let unavailable = |err: Error| format!("ToolHelp 0x{:08X}", err.code().0);
    // SAFETY: the snapshot enumerates process entries only. PID is ignored.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.map_err(unavailable)?;
    // SAFETY: the successful call transfers a unique handle to this scope.
    let snapshot = unsafe { Owned::new(raw) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut seen = Processes::default();
    // SAFETY: the snapshot is live, and entry has the required size.
    unsafe { Process32FirstW(*snapshot, &mut entry) }.map_err(unavailable)?;
    loop {
        let name = entry
            .szExeFile
            .split(|&c| c == 0)
            .next()
            .unwrap_or_default();
        seen.observe(&String::from_utf16_lossy(name));
        // SAFETY: same snapshot and writable entry for every iteration.
        match unsafe { Process32NextW(*snapshot, &mut entry) } {
            Ok(()) => {}
            Err(err) if err.code() == ERROR_NO_MORE_FILES.to_hresult() => return Ok(seen),
            Err(err) => return Err(unavailable(err)),
        }
    }
}

fn record_processes(data: &mut ValorantRuntimeEvidence, scan: Probe<Processes>) {
    // An incomplete walk cannot establish that a process is absent.
    data.riot_client_running = scan.as_ref().ok().map(|p| p.client);
    data.valorant_launcher_running = scan.as_ref().ok().map(|p| p.launcher);
    data.valorant_game_running = scan.as_ref().ok().map(|p| p.game);
    data.process_query_error = scan.err();
}

/// Lightweight service and process observations. No firmware or event scan,
/// no driver activation and no inference about a successful game launch.
pub fn collect_valorant_runtime() -> ValorantRuntimeEvidence {
    let (vanguard, pawnio_service, managed_pawnio_service) = services::read();
    let scan = processes();
    let mut data = ValorantRuntimeEvidence {
        vanguard,
        pawnio_service,
        managed_pawnio_service,
        observed_at_utc: std::time::SystemTime::now().into(),
        ..Default::default()
    };
    record_processes(&mut data, scan);
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_and_launcher_do_not_imply_a_game_process() {
        let mut seen = Processes::default();
        for name in [
            "RiotClientUx.exe",
            "FakeRiotClientServices.exe",
            "VALORANT.exe.bak",
            "VALORANT-Win64-Shipping.exe.old",
            "NotVALORANT-Win64-Shipping.exe",
        ] {
            seen.observe(name);
        }
        assert!(!seen.client && !seen.launcher && !seen.game);
        seen.observe("riotclientservices.EXE");
        seen.observe("Valorant.exe");
        assert!(seen.client && seen.launcher && !seen.game);
        seen.observe("valorant-WIN64-shipping.exe");
        seen.observe("unrelated.exe");
        assert!(seen.client && seen.launcher && seen.game);
    }

    #[test]
    fn process_query_failure_is_unknown_without_losing_driver_status() {
        let mut data = ValorantRuntimeEvidence {
            pawnio_service: "Running".into(),
            managed_pawnio_service: "Not Installed".into(),
            ..Default::default()
        };
        record_processes(&mut data, Ok(Processes::default()));
        assert_eq!(data.valorant_game_running, Some(false));
        record_processes(&mut data, Err("ToolHelp 0x80070005".into()));
        assert_eq!(data.pawnio_service, "Running");
        assert_eq!(data.managed_pawnio_service, "Not Installed");
        assert!(data.riot_client_running.is_none());
        assert!(data.valorant_launcher_running.is_none());
        assert!(data.valorant_game_running.is_none());
        assert_eq!(
            data.process_query_error.as_deref(),
            Some("ToolHelp 0x80070005")
        );
    }
}
