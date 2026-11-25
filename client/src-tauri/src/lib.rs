//! NovaDesk. On desktop the app is both host and viewer; on mobile (Android)
//! it is a viewer only: the host side (server, screen capture, input injection,
//! tray, autostart, updates) is not built there. It still browses the LAN for
//! hosts (discovery.rs), without announcing itself.

#[cfg(desktop)]
pub mod accesslog;
#[cfg(desktop)]
pub mod approval;
#[cfg(windows)]
pub mod agent;
#[cfg(desktop)]
pub mod clipboard;
#[cfg(desktop)]
mod desktop;
#[cfg(desktop)]
mod localfs;
#[cfg(mobile)]
mod mobile;

pub mod discovery;
#[cfg(windows)]
pub mod dxgi;
#[cfg(desktop)]
pub mod input;
#[cfg(desktop)]
pub mod inputblock;
#[cfg(desktop)]
pub mod internet;
#[cfg(desktop)]
pub mod playout;
#[cfg(desktop)]
pub mod privacy;
#[cfg(target_os = "linux")]
pub mod pwcapture;
#[cfg(target_os = "linux")]
pub mod x11capture;
#[cfg(target_os = "linux")]
pub mod screencast;
#[cfg(desktop)]
pub mod secure;
#[cfg(windows)]
pub mod securedesk;
#[cfg(desktop)]
pub mod server;
#[cfg(desktop)]
pub mod settings;
#[cfg(windows)]
mod sysservice;
pub mod channel;
#[cfg(desktop)]
pub mod transfer;
#[cfg(desktop)]
pub mod video;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(desktop)]
    desktop::run();
    #[cfg(mobile)]
    mobile::run();
}
