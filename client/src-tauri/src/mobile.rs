//! Mobile app: viewer only. It lists the hosts on the LAN like the desktop
//! dashboard does, without announcing the phone, and reaches hosts over the
//! Internet by their NovaDesk ID through the same local proxy as the desktop app.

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

/// Where the local proxy to Internet hosts listens (started on first use, see internet.rs).
#[tauri::command]
async fn internet_proxy() -> Result<crate::internet::ProxyInfo, String> {
    crate::internet::proxy().await
}

/// Internet ID a 9-digit NovaDesk ID points to (see "Short ID" in internet.rs).
#[tauri::command]
async fn resolve_short_id(id: String) -> Result<String, String> {
    crate::internet::resolve_short_id(&id).await
}

/// Direct or relayed path of the connection to an Internet host.
#[tauri::command]
fn internet_link(id: String) -> Option<crate::internet::LinkInfo> {
    crate::internet::link_info(&id)
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_barcode_scanner::init())
        .setup(|app| {
            let discovery = Discovery::browse_only()
                .inspect_err(|e| eprintln!("⚠️ [NovaDesk] Ricerca dei PC in rete non avviata: {}", e))
                .ok();
            app.manage(Lan(discovery));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![list_lan_devices, refresh_lan_devices, internet_proxy, resolve_short_id, internet_link])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
