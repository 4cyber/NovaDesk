//! Mobile app: viewer only. It lists the hosts on the LAN like the desktop
//! dashboard does, without announcing the phone.

use crate::discovery::{Discovery, LanDevice};
use tauri::{Manager, State};

/// `None`: discovery could not start (no network interface, multicast refused).
struct Lan(Option<Discovery>);

#[tauri::command]
fn list_lan_devices(lan: State<Lan>) -> Vec<LanDevice> {
    lan.0.as_ref().map(|d| d.devices()).unwrap_or_default()
}

/// The app is back in the foreground: look again (see `Discovery::refresh`).
#[tauri::command]
fn refresh_lan_devices(lan: State<Lan>) {
    if let Some(d) = lan.0.as_ref() {
        let _ = d.refresh();
    }
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let discovery = Discovery::browse_only()
                .inspect_err(|e| eprintln!("⚠️ [NovaDesk] Ricerca dei PC in rete non avviata: {}", e))
                .ok();
            app.manage(Lan(discovery));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![list_lan_devices, refresh_lan_devices])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
