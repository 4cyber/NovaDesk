//! Desktop agent: SYSTEM inside the user's session, started by the service.
//!
//! It serves the NovaDesk app of this session over a named pipe (`proto.rs`)
//! and, before every request, moves the serving thread to the desktop that
//! receives input: the user's, the UAC prompt or the lock screen. Only SYSTEM
//! may open those, which is the whole point of the service.
//!
//! Who may connect: the pipe's ACL allows SYSTEM and the user logged on in
//! this session, it refuses remote clients, and the client process must be the
//! `novadesk.exe` installed next to this executable, in this same session.

use std::ffi::c_void;
use std::fs::File;
use std::io::{Stdout, Write};
use std::os::windows::io::FromRawHandle;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use enigo::{Enigo, Settings};
use windows::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, GENERIC_ALL, HANDLE, HLOCAL, LocalFree, POINT};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_USER, TokenUser};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::RemoteDesktop::{ProcessIdToSessionId, WTSQueryUserToken};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, GetUserObjectInformationW, HDESK, OpenInputDesktop,
    SetThreadDesktop, UOI_NAME,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
use windows::core::{HSTRING, PWSTR};

use crate::dxgi::DxgiCapture;
use crate::install::{EXIT_FAILED, install_dir};
use crate::proto::{self, InputOp, KIND_JSON, KIND_PIXELS, Reply, Request};

/// Pipe connections served at the same time (one for input, one per streaming viewer).
const MAX_CLIENTS: u32 = 8;
/// Longest wait for a new frame in one `Capture` request.
const MAX_CAPTURE_WAIT_MS: u32 = 200;
/// How often the agent checks that the service is still there.
const WATCHDOG_INTERVAL: Duration = Duration::from_secs(3);

pub fn run() -> i32 {
    // Physical pixels like the app: with display scaling (125%) enigo's absolute
    // moves (GetSystemMetrics) and GetCursorPos were in logical units, so the
    // pointer landed off the point clicked in the viewer.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let Some(app) = install_dir().map(|dir| dir.join("novadesk.exe")) else { return EXIT_FAILED };
    let mut session = 0u32;
    if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }.is_err() {
        return EXIT_FAILED;
    }
    let Some(user_sid) = session_user_sid(session) else { return EXIT_FAILED };

    // Standard output is the pipe to the service: Ctrl+Alt+Del requests go there
    let service = Arc::new(Mutex::new(std::io::stdout()));
    {
        let service = service.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(WATCHDOG_INTERVAL);
                // The service stopped (or crashed): the agent must not outlive it
                if writeln!(service.lock().unwrap()).and_then(|_| service.lock().unwrap().flush()).is_err() {
                    std::process::exit(0);
                }
            }
        });
    }

    let sddl = HSTRING::from(format!("D:P(A;;GA;;;SY)(A;;GRGW;;;{})", user_sid));
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(&sddl, SDDL_REVISION_1, &mut descriptor, None) }
        .is_err()
    {
        return EXIT_FAILED;
    }
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    let name = HSTRING::from(proto::pipe_name(session));
    let mut first = true;
    loop {
        let mut open_mode = PIPE_ACCESS_DUPLEX;
        if first {
            // Fails if someone else already created a pipe with this name
            open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        let pipe = unsafe {
            CreateNamedPipeW(
                &name,
                open_mode,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                MAX_CLIENTS,
                1 << 20,
                1 << 16,
                0,
                Some(&attributes),
            )
        };
        if pipe.is_invalid() {
            if first {
                return EXIT_FAILED;
            }
            // All instances busy: wait for one to close
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        first = false;
        let connected = match unsafe { ConnectNamedPipe(pipe, None) } {
            Ok(()) => true,
            Err(e) => e.code() == ERROR_PIPE_CONNECTED.to_hresult(),
        };
        if !connected || !client_allowed(pipe, session, &app) {
            unsafe {
                let _ = CloseHandle(pipe);
            }
            continue;
        }
        let pipe = unsafe { File::from_raw_handle(pipe.0) };
        let service = service.clone();
        std::thread::spawn(move || serve(pipe, service));
    }
}

/// String SID of the user logged on in `session`.
fn session_user_sid(session: u32) -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        WTSQueryUserToken(session, &mut token).ok()?;
        let mut size = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut size);
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        let filled = GetTokenInformation(token, TokenUser, Some(buffer.as_mut_ptr() as *mut c_void), size, &mut size);
        let _ = CloseHandle(token);
        filled.ok()?;
        let user = &*(buffer.as_ptr() as *const TOKEN_USER);
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text).ok()?;
        let sid = text.to_string().ok();
        let _ = LocalFree(Some(HLOCAL(text.0 as *mut c_void)));
        sid
    }
}

/// True if the process at the other end is the NovaDesk app installed next to
/// the agent, running in the agent's session.
fn client_allowed(pipe: HANDLE, session: u32, app: &Path) -> bool {
    unsafe {
        let mut pid = 0u32;
        if GetNamedPipeClientProcessId(pipe, &mut pid).is_err() {
            return false;
        }
        let mut client_session = 0u32;
        if ProcessIdToSessionId(pid, &mut client_session).is_err() || client_session != session {
            return false;
        }
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut buffer = [0u16; 1024];
        let mut len = buffer.len() as u32;
        let named = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        if named.is_err() {
            return false;
        }
        let path = String::from_utf16_lossy(&buffer[..len as usize]);
        path.to_lowercase() == app.to_string_lossy().to_lowercase()
    }
}

/// The desktop the serving thread is attached to.
#[derive(Default)]
struct DesktopFollower {
    current: Option<HDESK>,
    name: String,
}

impl DesktopFollower {
    /// Moves the thread to the desktop that now receives input. True if it changed.
    fn follow(&mut self) -> bool {
        unsafe {
            let Ok(desktop) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(GENERIC_ALL.0)) else {
                return false;
            };
            let name = desktop_name(desktop);
            if self.current.is_some() && name == self.name {
                let _ = CloseDesktop(desktop);
                return false;
            }
            if SetThreadDesktop(desktop).is_err() {
                let _ = CloseDesktop(desktop);
                return false;
            }
            if let Some(old) = self.current.replace(desktop) {
                let _ = CloseDesktop(old);
            }
            self.name = name;
            true
        }
    }
}

impl Drop for DesktopFollower {
    fn drop(&mut self) {
        if let Some(desktop) = self.current.take() {
            unsafe {
                let _ = CloseDesktop(desktop);
            }
        }
    }
}

fn desktop_name(desktop: HDESK) -> String {
    let mut buffer = [0u16; 128];
    let mut needed = 0u32;
    let ok = unsafe {
        GetUserObjectInformationW(
            HANDLE(desktop.0),
            UOI_NAME,
            Some(buffer.as_mut_ptr() as *mut c_void),
            (buffer.len() * 2) as u32,
            Some(&mut needed),
        )
    };
    if ok.is_err() {
        return String::new();
    }
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

fn cursor_position() -> Option<(i32, i32)> {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) }.ok().map(|_| (point.x, point.y))
}

/// Serves one app connection until it closes or sends something invalid.
fn serve(mut pipe: File, service: Arc<Mutex<Stdout>>) {
    let mut desktop = DesktopFollower::default();
    let mut enigo: Option<Enigo> = None;
    let mut capture: Option<DxgiCapture> = None;
    // A frame went out on this connection since the capture was (re)created
    let mut sent_frame = false;

    loop {
        let Ok((kind, payload)) = proto::read_message(&mut pipe, proto::MAX_REQUEST) else { return };
        if kind != KIND_JSON {
            return;
        }
        let Ok(request) = serde_json::from_slice::<Request>(&payload) else { return };

        if desktop.follow() {
            // Both are tied to the desktop they were created on
            enigo = None;
            capture = None;
        }

        let written = match request {
            Request::Input(InputOp::CtrlAltDel) => {
                let mut out = service.lock().unwrap();
                let _ = writeln!(out, "sas").and_then(|_| out.flush());
                Ok(())
            }
            Request::Input(op) => {
                if enigo.is_none() {
                    enigo = Enigo::new(&Settings::default()).ok();
                }
                if let Some(enigo) = enigo.as_mut() {
                    op.apply(enigo);
                }
                Ok(())
            }
            Request::Status => proto::write_json(&mut pipe, &Reply::Status { desktop: desktop.name.clone() }),
            Request::Capture { x, y, timeout_ms } => {
                if capture.is_none() {
                    sent_frame = false;
                    match DxgiCapture::new(x, y) {
                        Ok(c) => capture = Some(c),
                        Err(e) => {
                            let reply = Reply::Error { message: e.to_string() };
                            if proto::write_json(&mut pipe, &reply).is_err() {
                                return;
                            }
                            continue;
                        }
                    }
                }
                let source = capture.as_mut().unwrap();
                match source.poll(timeout_ms.min(MAX_CAPTURE_WAIT_MS)) {
                    Ok(changed) => {
                        let (data, width, height) = source.frame();
                        if data.is_empty() || (!changed && sent_frame) {
                            proto::write_json(&mut pipe, &Reply::Unchanged)
                        } else {
                            sent_frame = true;
                            let header = proto::pixels_header(width, height, cursor_position());
                            proto::write_message(&mut pipe, KIND_PIXELS, &[&header, &data])
                        }
                    }
                    Err(e) => {
                        // Recreated on the next request (desktop switch, mode change...)
                        capture = None;
                        proto::write_json(&mut pipe, &Reply::Error { message: e.to_string() })
                    }
                }
            }
        };
        if written.is_err() {
            return;
        }
    }
}
