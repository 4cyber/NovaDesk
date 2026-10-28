//! Registration of the service, run elevated by the app and by the installer.
//! Results are exit codes (the commands run without a console).

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows_service::service::{
    ServiceAccess, ServiceErrorControl, ServiceInfo, ServiceStartType, ServiceState, ServiceType,
};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

pub const SERVICE_NAME: &str = "NovaDeskService";

pub const EXIT_OK: i32 = 0;
pub const EXIT_FAILED: i32 = 1;
/// Not installed under Program Files: refusing to run as SYSTEM from a folder users can write to.
pub const EXIT_UNSAFE_LOCATION: i32 = 2;
pub const EXIT_USAGE: i32 = 64;

/// The folder of this executable, if it is inside Program Files next to
/// `novadesk.exe`. Only administrators can change files there, so nobody else
/// can swap the program the service runs as SYSTEM.
pub fn install_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let program_files = unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.0 as *const _));
        text?
    };
    let prefix = format!("{}\\", program_files.trim_end_matches('\\')).to_lowercase();
    let inside = dir.to_string_lossy().to_lowercase().starts_with(&prefix);
    (inside && dir.join("novadesk.exe").is_file()).then(|| dir.to_path_buf())
}

fn manager(access: ServiceManagerAccess) -> windows_service::Result<ServiceManager> {
    ServiceManager::local_computer(None::<&str>, access)
}

pub fn install() -> i32 {
    let Some(dir) = install_dir() else { return EXIT_UNSAFE_LOCATION };
    let info = ServiceInfo {
        name: OsString::from(SERVICE_NAME),
        display_name: OsString::from("NovaDesk"),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: dir.join("novadesk-service.exe"),
        launch_arguments: vec![OsString::from("run")],
        dependencies: vec![],
        account_name: None,
        account_password: None,
    };
    let result = (|| -> windows_service::Result<()> {
        let manager = manager(ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)?;
        let access = ServiceAccess::CHANGE_CONFIG | ServiceAccess::START | ServiceAccess::QUERY_STATUS;
        let service = match manager.open_service(SERVICE_NAME, access) {
            Ok(service) => {
                service.change_config(&info)?;
                service
            }
            Err(_) => manager.create_service(&info, access)?,
        };
        service.set_description(
            "Permette a NovaDesk di mostrare e controllare la richiesta di amministratore (UAC), \
             la schermata di blocco e le finestre aperte come amministratore. Non comunica in rete.",
        )?;
        if service.query_status()?.current_state != ServiceState::Running {
            service.start::<&str>(&[])?;
        }
        Ok(())
    })();
    if result.is_ok() { EXIT_OK } else { EXIT_FAILED }
}

/// Stops the service and waits (up to 10 s) until it has.
fn stop_and_wait(service: &windows_service::service::Service) -> windows_service::Result<()> {
    if service.query_status()?.current_state != ServiceState::Stopped {
        let _ = service.stop();
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while service.query_status()?.current_state != ServiceState::Stopped && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

pub fn uninstall() -> i32 {
    let Ok(manager) = manager(ServiceManagerAccess::CONNECT) else { return EXIT_FAILED };
    let access = ServiceAccess::STOP | ServiceAccess::DELETE | ServiceAccess::QUERY_STATUS;
    // Not installed: nothing to do
    let Ok(service) = manager.open_service(SERVICE_NAME, access) else { return EXIT_OK };
    let _ = stop_and_wait(&service);
    if service.delete().is_ok() { EXIT_OK } else { EXIT_FAILED }
}

/// Used by the installer around an update (the running service locks its files).
pub fn stop() -> i32 {
    let Ok(manager) = manager(ServiceManagerAccess::CONNECT) else { return EXIT_FAILED };
    let Ok(service) = manager.open_service(SERVICE_NAME, ServiceAccess::STOP | ServiceAccess::QUERY_STATUS) else {
        return EXIT_OK;
    };
    if stop_and_wait(&service).is_ok() { EXIT_OK } else { EXIT_FAILED }
}

pub fn start() -> i32 {
    let Ok(manager) = manager(ServiceManagerAccess::CONNECT) else { return EXIT_FAILED };
    let Ok(service) = manager.open_service(SERVICE_NAME, ServiceAccess::START | ServiceAccess::QUERY_STATUS) else {
        return EXIT_OK;
    };
    match service.query_status() {
        Ok(status) if status.current_state == ServiceState::Running => EXIT_OK,
        _ => if service.start::<&str>(&[]).is_ok() { EXIT_OK } else { EXIT_FAILED },
    }
}
