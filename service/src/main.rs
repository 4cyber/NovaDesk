//! NovaDesk system service (Windows only).
//!
//! A normal process cannot see or control the UAC prompt, the lock screen or
//! windows opened as administrator. This executable splits the job in two:
//!
//! - `run`: the Windows service itself, as SYSTEM in session 0. It never
//!   touches the network: it only keeps one desktop agent alive in the session
//!   of whoever is logged on at the console, and sends Ctrl+Alt+Del for it.
//! - `agent`: started by the service as SYSTEM inside that session. It follows
//!   the desktop that receives input and serves capture and input to the
//!   NovaDesk app of that session over a local named pipe (`proto.rs`).
//!
//! The NovaDesk app stays the only process that talks to viewers, so a bug in
//! the network code never runs as SYSTEM.
//!
//! `install`, `uninstall`, `start` and `stop` are run elevated by the app's
//! settings and by the installer.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod agent;
#[cfg(windows)]
#[path = "../../client/src-tauri/src/dxgi.rs"]
mod dxgi;
#[cfg(windows)]
mod install;
// Shared with the app: some items are only used there
#[cfg(windows)]
#[allow(dead_code)]
mod proto;
#[cfg(windows)]
mod service;

// The app's Windows modules that talk to the service: compiled here only to
// type-check them, since the app crate does not build for Windows on Linux
#[cfg(all(windows, test))]
#[allow(dead_code, clippy::duplicate_mod)]
#[path = "../../client/src-tauri/src/agent.rs"]
mod app_agent;
// Used by the module above
#[cfg(all(windows, test))]
#[allow(dead_code)]
#[path = "../../client/src-tauri/src/channel.rs"]
mod channel;
#[cfg(all(windows, test))]
#[allow(dead_code)]
#[path = "../../client/src-tauri/src/sysservice.rs"]
mod app_sysservice;

fn main() {
    #[cfg(windows)]
    {
        let code = match std::env::args().nth(1).as_deref() {
            Some("run") => service::run_dispatcher(),
            Some("agent") => agent::run(),
            Some("install") => install::install(),
            Some("uninstall") => install::uninstall(),
            Some("start") => install::start(),
            Some("stop") => install::stop(),
            _ => install::EXIT_USAGE,
        };
        std::process::exit(code);
    }
    #[cfg(not(windows))]
    {
        eprintln!("novadesk-service funziona solo su Windows");
        std::process::exit(1);
    }
}
