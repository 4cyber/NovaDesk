//! Client of the desktop agent started by the NovaDesk system service
//! (Windows, `service/`). When the service runs, input goes through the agent,
//! so it also reaches the UAC prompt, the lock screen and windows opened as
//! administrator, and frames of those protected desktops come from it too.
//! Without the service every call fails fast and the app does it by itself.
//!
//! Self-contained (std, windows, serde_json): the service crate compiles it in
//! its tests to type-check it, since this crate does not build for Windows on Linux.

#[path = "../../../service/src/proto.rs"]
#[allow(dead_code)]
mod proto;

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::GetCurrentProcessId;

pub use proto::{InputOp, Pixels};
use proto::{KIND_JSON, KIND_PIXELS, Reply, Request};

/// After a failed connection, the agent is looked for again this much later.
const RETRY_INTERVAL: Duration = Duration::from_secs(2);

/// One connection to the agent, opened on first use and again after it breaks.
pub struct AgentLink {
    pipe: Mutex<Option<File>>,
    retry_at: Mutex<Option<Instant>>,
}

impl Default for AgentLink {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentLink {
    pub fn new() -> Self {
        Self { pipe: Mutex::new(None), retry_at: Mutex::new(None) }
    }

    fn connect() -> Option<File> {
        // The system service and its agent belong to the stable app
        if crate::channel::BETA {
            return None;
        }
        let mut session = 0u32;
        unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }.ok()?;
        OpenOptions::new()
            .read(true)
            .write(true)
            // The agent may identify us but never act as us
            .security_qos_flags(SECURITY_IDENTIFICATION.0)
            .open(proto::pipe_name(session))
            .ok()
    }

    /// Runs `f` on the connection; `None` if the agent is not reachable or the
    /// exchange failed (the connection is then dropped).
    fn with_pipe<R>(&self, f: impl FnOnce(&mut File) -> io::Result<R>) -> Option<R> {
        let mut pipe = self.pipe.lock().unwrap();
        if pipe.is_none() {
            let mut retry_at = self.retry_at.lock().unwrap();
            if retry_at.is_some_and(|at| Instant::now() < at) {
                return None;
            }
            *pipe = Self::connect();
            if pipe.is_none() {
                *retry_at = Some(Instant::now() + RETRY_INTERVAL);
                return None;
            }
        }
        let result = f(pipe.as_mut()?);
        if result.is_err() {
            *pipe = None;
        }
        result.ok()
    }

    /// True if the agent answers (the system service is running).
    pub fn available(&self) -> bool {
        self.with_pipe(|p| {
            proto::write_json(p, &Request::Status)?;
            proto::read_message(p, proto::MAX_REQUEST)
        })
        .is_some()
    }

    /// Sends one input action; false if the agent is not there.
    pub fn input(&self, op: InputOp) -> bool {
        self.with_pipe(|p| proto::write_json(p, &Request::Input(op))).is_some()
    }

    /// Next frame of the monitor at (`x`, `y`) on whatever desktop has input.
    /// `None`: no agent. `Some(Ok(None))`: unchanged. `Some(Err(..))`: the agent
    /// could not capture this time.
    pub fn capture(&self, x: i32, y: i32, timeout_ms: u32) -> Option<Result<Option<Pixels>, String>> {
        self.with_pipe(|p| {
            proto::write_json(p, &Request::Capture { x, y, timeout_ms })?;
            let (kind, payload) = proto::read_message(p, proto::MAX_REPLY)?;
            let invalid = || io::Error::new(io::ErrorKind::InvalidData, "risposta dell'agente non valida");
            match kind {
                KIND_PIXELS => proto::parse_pixels(payload).map(|px| Ok(Some(px))).ok_or_else(invalid),
                KIND_JSON => match serde_json::from_slice::<Reply>(&payload).map_err(|_| invalid())? {
                    Reply::Unchanged => Ok(Ok(None)),
                    Reply::Error { message } => Ok(Err(message)),
                    Reply::Status { .. } => Err(invalid()),
                },
                _ => Err(invalid()),
            }
        })
    }
}
