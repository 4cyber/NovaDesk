//! The NovaDesk system service as seen from the app's settings (Windows):
//! state, and turning it on or off by running `novadesk-service.exe` as
//! administrator (Windows asks for confirmation).
//!
//! Self-contained (std, windows): the service crate type-checks it in its tests.

use std::path::PathBuf;

use serde::Serialize;
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, WAIT_OBJECT_0};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS,
    SERVICE_RUNNING, SERVICE_STATUS,
};
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SHGetKnownFolderPath,
    ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{HSTRING, PCWSTR, w};

/// Must match `service/src/install.rs`.
const SERVICE_NAME: PCWSTR = w!("NovaDeskService");
const EXIT_UNSAFE_LOCATION: u32 = 2;
/// Longest wait for the elevated install/uninstall.
const ELEVATED_TIMEOUT_MS: u32 = 120_000;

#[derive(Serialize, Clone, Copy, Debug)]
pub struct ServiceState {
    /// NovaDesk is installed for all users (Program Files) with the service executable.
    pub available: bool,
    pub installed: bool,
    pub running: bool,
}

/// `novadesk-service.exe` next to this executable, if both are in Program Files.
fn service_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let program_files = unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.0 as *const _));
        text?
    };
    let prefix = format!("{}\\", program_files.trim_end_matches('\\')).to_lowercase();
    let service = dir.join("novadesk-service.exe");
    (dir.to_string_lossy().to_lowercase().starts_with(&prefix) && service.is_file()).then_some(service)
}

pub fn state() -> ServiceState {
    let available = service_exe().is_some();
    unsafe {
        let Ok(manager) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) else {
            return ServiceState { available, installed: false, running: false };
        };
        let (installed, running) = match OpenServiceW(manager, SERVICE_NAME, SERVICE_QUERY_STATUS) {
            Ok(service) => {
                let mut status = SERVICE_STATUS::default();
                let running = QueryServiceStatus(service, &mut status).is_ok() && status.dwCurrentState == SERVICE_RUNNING;
                let _ = CloseServiceHandle(service);
                (true, running)
            }
            Err(_) => (false, false),
        };
        let _ = CloseServiceHandle(manager);
        ServiceState { available, installed, running }
    }
}

/// Installs and starts the service, or stops and removes it. Blocks until done.
pub fn set_enabled(enabled: bool) -> Result<ServiceState, String> {
    let exe = service_exe().ok_or(
        "Il servizio richiede NovaDesk installato per tutti gli utenti (in Programmi): reinstallalo con l'installer.",
    )?;
    let file = HSTRING::from(exe.as_os_str());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: if enabled { w!("install") } else { w!("uninstall") },
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        if let Err(e) = ShellExecuteExW(&mut info) {
            return Err(if e.code() == ERROR_CANCELLED.to_hresult() {
                "Richiesta di amministratore annullata".into()
            } else {
                format!("Impossibile avviare il servizio: {}", e.message())
            });
        }
        let process = info.hProcess;
        let finished = WaitForSingleObject(process, ELEVATED_TIMEOUT_MS) == WAIT_OBJECT_0;
        let mut code = 1u32;
        let _ = GetExitCodeProcess(process, &mut code);
        let _ = CloseHandle(process);
        if !finished {
            return Err("Il servizio non ha risposto in tempo".into());
        }
        match code {
            0 => Ok(state()),
            EXIT_UNSAFE_LOCATION => Err("NovaDesk non è installato in Programmi: il servizio non può partire da qui".into()),
            _ if enabled => Err("Installazione del servizio non riuscita".into()),
            _ => Err("Rimozione del servizio non riuscita".into()),
        }
    }
}
