//! The Windows service (SYSTEM, session 0): keeps one desktop agent running in
//! the console session while someone is logged on, and sends Ctrl+Alt+Del when
//! the agent asks (Windows accepts it only from a service).

use std::ffi::{OsString, c_void};
use std::io::{BufRead, BufReader};
use std::os::windows::io::FromRawHandle;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation, WAIT_OBJECT_0};
use windows::Win32::Security::{
    DuplicateTokenEx, SECURITY_ATTRIBUTES, SecurityImpersonation, SetTokenInformation, TOKEN_ALL_ACCESS,
    TokenPrimary, TokenSessionId,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, RRF_RT_REG_DWORD, RegCloseKey, RegDeleteValueW,
    RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows::Win32::System::RemoteDesktop::{WTSGetActiveConsoleSessionId, WTSQueryUserToken};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessAsUserW, GetCurrentProcess, OpenProcessToken, PROCESS_INFORMATION,
    STARTF_USESTDHANDLES, STARTUPINFOW, TerminateProcess, WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR, s, w};
use windows_service::service::{
    ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::{define_windows_service, service_dispatcher};

use crate::install::{EXIT_FAILED, EXIT_OK, SERVICE_NAME};

/// How often the service checks the console session and the agent.
const TICK: Duration = Duration::from_secs(1);
/// Wait before starting the agent again after it exited.
const RESTART_DELAY: Duration = Duration::from_secs(3);
/// Minimum interval between two Ctrl+Alt+Del.
const SAS_INTERVAL: Duration = Duration::from_secs(2);

define_windows_service!(ffi_service_main, service_main);

pub fn run_dispatcher() -> i32 {
    if service_dispatcher::start(SERVICE_NAME, ffi_service_main).is_ok() { EXIT_OK } else { EXIT_FAILED }
}

fn service_main(_args: Vec<OsString>) {
    let _ = run_service();
}

fn status(state: ServiceState) -> ServiceStatus {
    ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: if state == ServiceState::Running {
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
        } else {
            ServiceControlAccept::empty()
        },
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::default(),
        process_id: None,
    }
}

fn run_service() -> windows_service::Result<()> {
    let (stop_tx, stop_rx) = mpsc::channel();
    let handle = service_control_handler::register(SERVICE_NAME, move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let _ = stop_tx.send(());
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    })?;
    handle.set_service_status(status(ServiceState::Running))?;

    let mut supervisor = Supervisor::default();
    loop {
        supervisor.tick();
        match stop_rx.recv_timeout(TICK) {
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            _ => break,
        }
    }
    supervisor.stop_agent();
    handle.set_service_status(status(ServiceState::Stopped))
}

/// The running agent: its process and the session it serves.
struct Agent {
    session: u32,
    process: HANDLE,
}

#[derive(Default)]
struct Supervisor {
    agent: Option<Agent>,
    restart_at: Option<Instant>,
}

impl Supervisor {
    fn tick(&mut self) {
        let session = unsafe { WTSGetActiveConsoleSessionId() };
        // No console session (switching users) or nobody logged on: no app to serve
        let wanted = (session != u32::MAX && user_logged_on(session)).then_some(session);

        if let Some(agent) = &self.agent {
            let exited = unsafe { WaitForSingleObject(agent.process, 0) } == WAIT_OBJECT_0;
            if exited || wanted != Some(agent.session) {
                self.stop_agent();
                if exited {
                    self.restart_at = Some(Instant::now() + RESTART_DELAY);
                }
            }
        }
        if self.agent.is_none()
            && let Some(session) = wanted
            && self.restart_at.is_none_or(|at| Instant::now() >= at)
        {
            match unsafe { spawn_agent(session) } {
                Ok(process) => self.agent = Some(Agent { session, process }),
                Err(_) => self.restart_at = Some(Instant::now() + RESTART_DELAY),
            }
        }
    }

    fn stop_agent(&mut self) {
        if let Some(agent) = self.agent.take() {
            unsafe {
                let _ = TerminateProcess(agent.process, 0);
                let _ = CloseHandle(agent.process);
            }
        }
    }
}

fn user_logged_on(session: u32) -> bool {
    let mut token = HANDLE::default();
    unsafe {
        let ok = WTSQueryUserToken(session, &mut token).is_ok();
        if ok {
            let _ = CloseHandle(token);
        }
        ok
    }
}

/// Starts `novadesk-service.exe agent` as SYSTEM in `session`, on the user's
/// desktop. Its standard output is a pipe back to the service: the agent
/// writes `sas` lines there to ask for Ctrl+Alt+Del.
unsafe fn spawn_agent(session: u32) -> windows::core::Result<HANDLE> {
    unsafe {
        let mut own = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut own)?;
        let mut token = HANDLE::default();
        let duplicated = DuplicateTokenEx(own, TOKEN_ALL_ACCESS, None, SecurityImpersonation, TokenPrimary, &mut token);
        let _ = CloseHandle(own);
        duplicated?;
        let result = (|| {
            SetTokenInformation(token, TokenSessionId, &session as *const u32 as *const c_void, 4)?;

            let inherit = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: std::ptr::null_mut(),
                bInheritHandle: true.into(),
            };
            let (mut read, mut write) = (HANDLE::default(), HANDLE::default());
            CreatePipe(&mut read, &mut write, Some(&inherit), 0)?;
            // Only the write end goes to the agent
            SetHandleInformation(read, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))?;

            let exe = std::env::current_exe().map_err(|_| windows::core::Error::from_thread())?;
            let mut command: Vec<u16> = format!("\"{}\" agent", exe.display()).encode_utf16().chain([0]).collect();
            let mut desktop: Vec<u16> = "winsta0\\default".encode_utf16().chain([0]).collect();
            let startup = STARTUPINFOW {
                cb: size_of::<STARTUPINFOW>() as u32,
                lpDesktop: PWSTR(desktop.as_mut_ptr()),
                dwFlags: STARTF_USESTDHANDLES,
                hStdOutput: write,
                ..Default::default()
            };
            let mut info = PROCESS_INFORMATION::default();
            let created = CreateProcessAsUserW(
                Some(token),
                PCWSTR::null(),
                Some(PWSTR(command.as_mut_ptr())),
                None,
                None,
                true,
                CREATE_NO_WINDOW,
                None,
                PCWSTR::null(),
                &startup,
                &mut info,
            );
            let _ = CloseHandle(write);
            if let Err(e) = created {
                let _ = CloseHandle(read);
                return Err(e);
            }
            let _ = CloseHandle(info.hThread);

            let pipe = std::fs::File::from_raw_handle(read.0);
            std::thread::spawn(move || serve_sas_requests(pipe));
            Ok(info.hProcess)
        })();
        let _ = CloseHandle(token);
        result
    }
}

/// Reads the agent's requests until it exits (the pipe then breaks).
fn serve_sas_requests(pipe: std::fs::File) {
    let mut last: Option<Instant> = None;
    for line in BufReader::new(pipe).lines() {
        let Ok(line) = line else { break };
        if line.trim() == "sas" && last.is_none_or(|at| at.elapsed() >= SAS_INTERVAL) {
            last = Some(Instant::now());
            send_sas();
        }
    }
}

const POLICY_KEY: PCWSTR = w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System");
const SAS_POLICY: PCWSTR = w!("SoftwareSASGeneration");

/// Sends Ctrl+Alt+Del. Windows accepts a software one from a service only if
/// the `SoftwareSASGeneration` policy allows services (1 or 3): if it does
/// not, it is allowed just for this call and then put back as it was.
fn send_sas() {
    unsafe {
        let Ok(library) = LoadLibraryW(w!("sas.dll")) else { return };
        let Some(proc) = GetProcAddress(library, s!("SendSAS")) else { return };
        let send: unsafe extern "system" fn(i32) = std::mem::transmute(proc);

        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, POLICY_KEY, None, KEY_QUERY_VALUE | KEY_SET_VALUE, &mut key).is_err() {
            send(0);
            return;
        }
        let mut previous = 0u32;
        let mut size = 4u32;
        let had_value = RegGetValueW(
            key,
            PCWSTR::null(),
            SAS_POLICY,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut previous as *mut u32 as *mut c_void),
            Some(&mut size),
        )
        .is_ok();
        let allowed = had_value && (previous == 1 || previous == 3);
        if !allowed {
            let _ = RegSetValueExW(key, SAS_POLICY, None, REG_DWORD, Some(&1u32.to_le_bytes()));
        }
        // FALSE: the caller is a service, not an Ease of Access application
        send(0);
        if !allowed {
            if had_value {
                let _ = RegSetValueExW(key, SAS_POLICY, None, REG_DWORD, Some(&previous.to_le_bytes()));
            } else {
                let _ = RegDeleteValueW(key, SAS_POLICY);
            }
        }
        let _ = RegCloseKey(key);
    }
}
