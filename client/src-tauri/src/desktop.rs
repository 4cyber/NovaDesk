//! Desktop app: host (server, capture, input, tray, autostart, updates) and viewer.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use serde::Serialize;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, UserAttentionType, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::discovery;
use crate::localfs;
use crate::server::{AppState, HostConfig, create_initial_state, start_server, generate_password};

#[tauri::command]
fn get_host_config(state: State<Arc<AppState>>) -> HostConfig {
    current_config(&state)
}

/// The host's configuration with the address it has now: it changes with the network,
/// and at login the app starts before the Wi-Fi is up.
fn current_config(state: &AppState) -> HostConfig {
    let ip = crate::server::get_local_ip();
    let mut config = state.config.write().unwrap();
    config.host_ip = ip;
    config.clone()
}

/// Local clipboard text, for the viewer's shared clipboard.
#[tauri::command]
async fn clipboard_get(state: State<'_, Arc<AppState>>) -> Result<Option<String>, ()> {
    let state = state.inner().clone();
    Ok(tauri::async_runtime::spawn_blocking(move || state.clipboard.get_text()).await.unwrap_or(None))
}

#[tauri::command]
async fn clipboard_set(state: State<'_, Arc<AppState>>, text: String) -> Result<(), String> {
    let state = state.inner().clone();
    let ok = tauri::async_runtime::spawn_blocking(move || state.clipboard.set_text(&text)).await.unwrap_or(false);
    if ok { Ok(()) } else { Err("Impossibile scrivere il testo copiato negli appunti di questo PC".into()) }
}

/// Files copied on this computer (empty if the clipboard holds something else).
#[tauri::command]
async fn clipboard_files(state: State<'_, Arc<AppState>>) -> Result<Vec<String>, ()> {
    let state = state.inner().clone();
    let files = tauri::async_runtime::spawn_blocking(move || state.clipboard.get_files()).await.ok().flatten();
    Ok(files.unwrap_or_default().iter().map(|p| p.to_string_lossy().into_owned()).collect())
}

/// Puts received files on this computer's clipboard, ready to be pasted.
#[tauri::command]
async fn clipboard_set_files(state: State<'_, Arc<AppState>>, paths: Vec<String>) -> Result<(), String> {
    let state = state.inner().clone();
    let paths: Vec<std::path::PathBuf> = paths.into_iter().map(Into::into).collect();
    let ok = tauri::async_runtime::spawn_blocking(move || {
        // Only files received from the remote PC (clipboard_paste_dir)
        paths.iter().all(|p| crate::clipboard::in_paste_area(p)) && state.clipboard.set_files(&paths)
    })
    .await
    .unwrap_or(false);
    if ok { Ok(()) } else { Err("Impossibile mettere i file negli appunti".into()) }
}

/// Fresh folder where files copied on the remote PC are received.
#[tauri::command]
async fn clipboard_paste_dir() -> Result<String, String> {
    crate::clipboard::paste_dir().map(|d| d.to_string_lossy().into_owned()).map_err(|e| e.to_string())
}

#[tauri::command]
fn regenerate_password(state: State<Arc<AppState>>) -> String {
    let new_pass = generate_password();
    state.config.write().unwrap().password = new_pass.clone();
    new_pass
}

/// Settings as shown in the settings dialog.
#[derive(Serialize)]
struct SettingsView {
    autostart: bool,
    start_minimized: bool,
    close_to_tray: bool,
    unattended_enabled: bool,
    lan_visible: bool,
    /// False when no tray icon could be created: tray options are then unavailable.
    tray_available: bool,
    /// The fixed password is long enough for the system service.
    unattended_strong: bool,
    allow_access_requests: bool,
    confirm_every_connection: bool,
    video_codec: bool,
    web_client: bool,
    files_only_read_only: bool,
    /// The fixed password or the Internet key in settings.json could not be unsealed.
    secrets_unreadable: bool,
}

/// Whether the tray icon exists (needs AppIndicator support on Linux).
struct TrayAvailable(AtomicBool);

#[tauri::command]
fn get_settings(app: AppHandle, state: State<Arc<AppState>>, tray: State<TrayAvailable>) -> SettingsView {
    let s = state.settings.read().unwrap();
    SettingsView {
        autostart: app.autolaunch().is_enabled().unwrap_or(false),
        start_minimized: s.start_minimized,
        close_to_tray: s.close_to_tray,
        unattended_enabled: s.unattended_enabled(),
        lan_visible: s.lan_visible,
        tray_available: tray.0.load(Ordering::Relaxed),
        unattended_strong: s.unattended_password_strong,
        allow_access_requests: s.allow_access_requests,
        confirm_every_connection: s.confirm_every_connection,
        video_codec: s.video_codec,
        web_client: s.web_client,
        files_only_read_only: s.files_only_read_only,
        secrets_unreadable: s.secrets_unreadable(),
    }
}

/// The Windows system service, for the settings dialog.
#[derive(Serialize, Default)]
struct SystemServiceView {
    /// False outside Windows: the section is not shown.
    supported: bool,
    /// NovaDesk is installed in Program Files with the service executable.
    available: bool,
    installed: bool,
    running: bool,
}

#[cfg(windows)]
impl From<crate::sysservice::ServiceState> for SystemServiceView {
    fn from(s: crate::sysservice::ServiceState) -> Self {
        Self { supported: true, available: s.available, installed: s.installed, running: s.running }
    }
}

/// True if the system service is installed (Windows).
fn system_service_installed() -> bool {
    #[cfg(windows)]
    {
        crate::sysservice::state().installed
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[tauri::command]
async fn get_system_service() -> Result<SystemServiceView, ()> {
    #[cfg(windows)]
    {
        Ok(tauri::async_runtime::spawn_blocking(|| crate::sysservice::state().into()).await.unwrap_or_default())
    }
    #[cfg(not(windows))]
    {
        Ok(SystemServiceView::default())
    }
}

/// Turns the system service on or off (Windows asks for administrator rights).
#[tauri::command]
async fn set_system_service(state: State<'_, Arc<AppState>>, enabled: bool) -> Result<SystemServiceView, String> {
    if enabled {
        let s = state.settings.read().unwrap();
        if !(s.unattended_enabled() && s.unattended_password_strong) {
            return Err(format!(
                "Prima imposta una password fissa di almeno {} caratteri: con il servizio attivo chi si collega controlla anche la schermata di blocco",
                crate::settings::MIN_SERVICE_PASSWORD_LEN
            ));
        }
    }
    #[cfg(windows)]
    {
        tauri::async_runtime::spawn_blocking(move || crate::sysservice::set_enabled(enabled))
            .await
            .map_err(|e| e.to_string())?
            .map(Into::into)
    }
    #[cfg(not(windows))]
    {
        let _ = enabled;
        Err("Il servizio di sistema esiste solo su Windows".into())
    }
}

#[tauri::command]
fn set_autostart(app: AppHandle, enabled: bool) -> Result<(), String> {
    let launcher = app.autolaunch();
    let result = if enabled { launcher.enable() } else { launcher.disable() };
    result.map_err(|e| format!("Impossibile modificare l'avvio automatico: {}", e))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // one optional field per setting, as the dialog sends them
fn update_settings(
    state: State<Arc<AppState>>,
    start_minimized: Option<bool>,
    close_to_tray: Option<bool>,
    lan_visible: Option<bool>,
    allow_access_requests: Option<bool>,
    confirm_every_connection: Option<bool>,
    video_codec: Option<bool>,
    web_client: Option<bool>,
    files_only_read_only: Option<bool>,
) -> Result<(), String> {
    if let Some(v) = video_codec {
        crate::video::set_enabled(v);
    }
    if let (Some(v), Some(d)) = (lan_visible, state.discovery.get()) {
        d.set_visible(v);
    }
    let mut s = state.settings.write().unwrap();
    if let Some(v) = lan_visible {
        s.lan_visible = v;
    }
    if let Some(v) = start_minimized {
        s.start_minimized = v;
    }
    if let Some(v) = close_to_tray {
        s.close_to_tray = v;
    }
    if let Some(v) = allow_access_requests {
        s.allow_access_requests = v;
    }
    if let Some(v) = confirm_every_connection {
        s.confirm_every_connection = v;
    }
    if let Some(v) = video_codec {
        s.video_codec = v;
    }
    if let Some(v) = web_client {
        s.web_client = v;
    }
    if let Some(v) = files_only_read_only {
        s.files_only_read_only = v;
    }
    s.save()
}

/// Internet access as shown in the settings.
#[derive(Serialize)]
struct InternetView {
    enabled: bool,
    /// Relay of one's own, if set.
    relay_url: Option<String>,
    #[serde(flatten)]
    status: crate::internet::InternetStatus,
}

async fn internet_view(state: &Arc<AppState>) -> InternetView {
    let status = state.internet.lock().await.as_ref().map(|h| h.status()).unwrap_or_default();
    let s = state.settings.read().unwrap();
    InternetView { enabled: s.internet_enabled, relay_url: s.relay_url.clone(), status }
}

#[tauri::command]
async fn get_internet(state: State<'_, Arc<AppState>>) -> Result<InternetView, ()> {
    Ok(internet_view(state.inner()).await)
}

/// Turns Internet access on or off and sets the relay (`None` or empty: n0's public ones).
#[tauri::command]
async fn set_internet(state: State<'_, Arc<AppState>>, enabled: bool, relay_url: Option<String>) -> Result<InternetView, String> {
    let relay_url = relay_url.map(|r| r.trim().to_string()).filter(|r| !r.is_empty());
    if let Some(relay) = &relay_url {
        crate::internet::validate_relay(relay)?;
    }
    {
        let mut s = state.settings.write().unwrap();
        s.internet_enabled = enabled;
        s.relay_url = relay_url;
        s.save()?;
    }
    let state = state.inner().clone();
    crate::server::apply_internet_settings(&state).await?;
    Ok(internet_view(&state).await)
}

/// QR code (SVG) of this host's Internet link, while Internet access is on.
#[tauri::command]
async fn internet_qr(state: State<'_, Arc<AppState>>) -> Result<String, String> {
    let id = state.internet.lock().await.as_ref().and_then(|h| h.status().id).ok_or("Accesso via Internet spento")?;
    crate::internet::qr_svg(&id)
}

/// QR code (SVG) for the sidebar: ID, address, Internet ID and the temporary password,
/// read by the phone app to connect without typing (`internet::connect_link`).
#[tauri::command]
async fn connect_qr(state: State<'_, Arc<AppState>>) -> Result<String, String> {
    let internet_id = state.internet.lock().await.as_ref().and_then(|h| h.status().id);
    let link = {
        let cfg = current_config(&state);
        crate::internet::connect_link(&cfg.device_id, &format!("{}:{}", cfg.host_ip, cfg.port), internet_id.as_deref(), &cfg.password)
    };
    crate::internet::text_qr_svg(&link)
}

/// Where the viewer's local proxy to Internet hosts listens (started on first use).
#[tauri::command]
async fn internet_proxy() -> Result<crate::internet::ProxyInfo, String> {
    crate::internet::proxy().await
}

/// Internet ID a 9-digit NovaDesk ID points to (see "Short ID" in internet.rs).
#[tauri::command]
async fn resolve_short_id(id: String) -> Result<String, String> {
    crate::internet::resolve_short_id(&id).await
}

/// Direct or relayed path of the viewer's connection to an Internet host.
#[tauri::command]
fn internet_link(id: String) -> Option<crate::internet::LinkInfo> {
    crate::internet::link_info(&id)
}

/// Access requests waiting for an answer (also those whose event the window missed).
#[tauri::command]
fn get_access_requests(state: State<Arc<AppState>>) -> Vec<crate::approval::AccessRequest> {
    state.approvals.pending()
}

/// Accetta / Rifiuta; false if the request is gone (timed out or the viewer left).
#[tauri::command]
fn answer_access_request(state: State<Arc<AppState>>, id: u64, accept: bool) -> bool {
    state.approvals.answer(id, accept)
}

/// Who connected to this PC, newest first (also the sessions in progress).
#[tauri::command]
fn get_access_log(state: State<Arc<AppState>>) -> Vec<crate::accesslog::Entry> {
    state.access_log.entries()
}

#[tauri::command]
fn clear_access_log(state: State<Arc<AppState>>) {
    state.access_log.clear();
}

/// Ends a session in progress; false if it had already ended.
#[tauri::command]
fn disconnect_session(state: State<Arc<AppState>>, id: u64) -> bool {
    state.access_log.disconnect(id)
}

/// NovaDesk hosts found on the local network (mDNS).
#[tauri::command]
fn list_lan_devices(state: State<Arc<AppState>>) -> Vec<discovery::LanDevice> {
    state.discovery.get().map(|d| d.devices()).unwrap_or_default()
}

/// Sets the fixed password for unattended access; `None` disables it.
#[tauri::command]
async fn set_unattended_password(state: State<'_, Arc<AppState>>, password: Option<String>) -> Result<(), String> {
    if tauri::async_runtime::spawn_blocking(system_service_installed).await.unwrap_or(false) {
        let min = crate::settings::MIN_SERVICE_PASSWORD_LEN;
        match password.as_deref() {
            None => return Err("Con il servizio di sistema attivo serve una password fissa: disattiva prima il servizio".into()),
            Some(p) if p.chars().count() < min => {
                return Err(format!("Con il servizio di sistema attivo la password deve avere almeno {} caratteri", min));
            }
            Some(_) => {}
        }
    }
    let mut updated = state.settings.read().unwrap().clone();
    // Hashing is slow on purpose: keep it off the main thread
    let updated = tauri::async_runtime::spawn_blocking(move || {
        updated.set_unattended_password(password.as_deref()).map(|_| updated)
    })
    .await
    .map_err(|e| e.to_string())??;
    // Only the password: other settings may have changed meanwhile
    let mut settings = state.settings.write().unwrap();
    let mut merged = settings.clone();
    merged.take_password_from(updated);
    merged.save()?;
    *settings = merged;
    Ok(())
}

/// Update found by `check_update`, installed by `install_update`.
#[derive(Default)]
struct PendingUpdate(Mutex<Option<Update>>);

#[derive(Serialize)]
struct UpdateInfo {
    version: String,
    current_version: String,
    notes: Option<String>,
}

/// Looks for a newer release on GitHub (signed `latest.json`).
#[tauri::command]
async fn check_update(app: AppHandle, pending: State<'_, PendingUpdate>) -> Result<Option<UpdateInfo>, String> {
    // The beta is installed by hand from the CI: the stable release is another app
    if crate::channel::BETA {
        return Ok(None);
    }
    let update = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| format!("Controllo aggiornamenti non riuscito: {}", e))?;
    let info = update.as_ref().map(|u| UpdateInfo {
        version: u.version.clone(),
        current_version: u.current_version.clone(),
        notes: u.body.clone(),
    });
    *pending.0.lock().unwrap() = update;
    Ok(info)
}

/// Downloads and installs the pending update (signature checked), then restarts.
/// Only on request: restarting by itself would cut off a remote session in progress.
#[tauri::command]
async fn install_update(app: AppHandle, pending: State<'_, PendingUpdate>) -> Result<(), String> {
    let update = pending.0.lock().unwrap().clone().ok_or("Nessun aggiornamento da installare")?;
    update
        .download_and_install(|_, _| {}, || {})
        .await
        .map_err(|e| format!("Aggiornamento non riuscito: {}", e))?;
    app.restart();
}

fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Brings the main window up for an incoming access request without stealing
/// keyboard focus from whatever the user is currently typing in.
fn alert_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        if !window.is_visible().unwrap_or(true) {
            let _ = window.unminimize();
            let _ = window.show();
        } else if window.is_minimized().unwrap_or(false) {
            let _ = window.unminimize();
        }
        if !window.is_focused().unwrap_or(false) {
            let _ = window.request_user_attention(Some(UserAttentionType::Critical));
        }
    }
}

fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Apri NovaDesk", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "Esci", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &separator, &quit])?;

    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip("NovaDesk")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        // Windows/macOS only: on Linux the tray icon just opens its menu
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_main_window(tray.app_handle());
            }
        });
    // Symbol without the "NovaDesk" lettering, which is unreadable at tray size
    match tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png")) {
        Ok(icon) => builder = builder.icon(icon),
        Err(_) => {
            if let Some(icon) = app.default_window_icon() {
                builder = builder.icon(icon.clone());
            }
        }
    }
    builder.build(app)?;
    Ok(())
}

/// Argument the autostart entry launches the app with.
const AUTOSTART_ARG: &str = "--minimized";

const USAGE: &str = "\
NovaDesk Ultra

Uso:
  novadesk                       Avvia l'app con interfaccia grafica
  novadesk --minimized           Come sopra, ma resta nella tray se impostato (avvio automatico)
  novadesk --server [opzioni]    Avvia solo il server host, senza interfaccia

Opzioni (--server):
  --password <pw>   Password fissa (default: variabile NOVADESK_PASSWORD, altrimenti casuale)
  --port <porta>    Porta HTTP/WebSocket (default: 7860, NovaDesk Beta: 7870)
  -h, --help        Mostra questo aiuto";

/// Options of the headless host mode (`--server`).
struct ServerOptions {
    password: Option<String>,
    port: Option<u16>,
}

enum Mode {
    Gui,
    Server(ServerOptions),
    Help,
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Mode, String> {
    let mut server = false;
    let mut opts = ServerOptions { password: None, port: None };
    let mut args = args.peekable();

    while let Some(arg) = args.next() {
        // Accept both `--opt value` and `--opt=value`
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        let mut value = |name: &str| {
            inline.clone().or_else(|| args.next()).ok_or(format!("{} richiede un valore", name))
        };
        match name.as_str() {
            "--server" | "--headless" => server = true,
            "--password" => opts.password = Some(value("--password")?),
            "--port" => {
                let v = value("--port")?;
                opts.port = Some(v.parse().map_err(|_| format!("Porta non valida: {}", v))?);
            }
            "-h" | "--help" => return Ok(Mode::Help),
            // Ignore anything else (e.g. arguments the OS or the desktop launcher adds)
            _ => {}
        }
    }

    if !server {
        if opts.password.is_some() || opts.port.is_some() {
            return Err("--password e --port valgono solo con --server".into());
        }
        return Ok(Mode::Gui);
    }
    Ok(Mode::Server(opts))
}

/// Release builds on Windows have no console: reuse the one of the launching shell.
#[cfg(windows)]
fn attach_parent_console() {
    use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

/// Makes screen sizes and pointer coordinates physical pixels. The GUI gets
/// this from tao when it opens the window; without it, display scaling makes
/// enigo (logical GetSystemMetrics) disagree with xcap (physical capture).
#[cfg(windows)]
fn enable_dpi_awareness() {
    use windows_sys::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Runs only the HTTP + WebSocket host, without the Tauri window.
fn run_server(opts: ServerOptions) {
    #[cfg(windows)]
    enable_dpi_awareness();
    let state = create_initial_state();
    {
        let mut cfg = state.config.write().unwrap();
        if let Some(password) = opts.password.or_else(|| std::env::var("NOVADESK_PASSWORD").ok()) {
            cfg.password = password;
        }
        if let Some(port) = opts.port {
            cfg.port = port;
        }
        println!("🖥️  NovaDesk Ultra - modalità server (senza interfaccia)");
        println!("   ID:       {}", cfg.device_id);
        println!("   Indirizzo: {}:{}", cfg.host_ip, cfg.port);
        println!("   Password: {}", cfg.password);
    }

    let runtime = tokio::runtime::Runtime::new().expect("impossibile avviare il runtime Tokio");
    runtime.block_on(async move {
        tokio::select! {
            // start_server only returns if the server could not start
            _ = start_server(state) => std::process::exit(1),
            _ = tokio::signal::ctrl_c() => println!("👋 [NovaDesk Host] Arresto server."),
        }
    });
}

pub fn run() {
    match parse_args(std::env::args().skip(1)) {
        Ok(Mode::Gui) => run_gui(),
        Ok(Mode::Server(opts)) => {
            #[cfg(windows)]
            attach_parent_console();
            run_server(opts);
        }
        Ok(Mode::Help) => {
            #[cfg(windows)]
            attach_parent_console();
            println!("{}", USAGE);
        }
        Err(e) => {
            #[cfg(windows)]
            attach_parent_console();
            eprintln!("Errore: {}\n\n{}", e, USAGE);
            std::process::exit(2);
        }
    }
}

fn run_gui() {
    let app_state = create_initial_state();
    let server_state = app_state.clone();

    // Start background HTTP + WebSocket server (port 7860, beta 7870)
    tauri::async_runtime::spawn(async move {
        start_server(server_state).await;
    });

    tauri::Builder::default()
        // Launching NovaDesk again shows the running instance (which owns the port)
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main_window(app)))
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec![AUTOSTART_ARG])))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_opener::init())
        .manage(app_state)
        .manage(PendingUpdate::default())
        .manage(TrayAvailable(AtomicBool::new(false)))
        .manage(localfs::LocalWrites::default())
        .setup(|app| {
            // Access requests (temporary password) come up even with the window in the tray
            let handle = app.handle().clone();
            app.state::<Arc<AppState>>().approvals.set_notifier(move |request| {
                alert_main_window(&handle);
                let _ = handle.emit("access-request", request.clone());
            });
            let tray_ok = match build_tray(app) {
                Ok(()) => true,
                Err(e) => {
                    eprintln!("ℹ️ [NovaDesk] Icona nella tray non disponibile: {}", e);
                    false
                }
            };
            app.state::<TrayAvailable>().0.store(tray_ok, Ordering::Relaxed);

            // The window starts hidden (tauri.conf.json) to avoid a flash when staying in the tray
            let autostarted = std::env::args().any(|a| a == AUTOSTART_ARG);
            let start_minimized = app.state::<Arc<AppState>>().settings.read().unwrap().start_minimized;
            if !(autostarted && start_minimized && tray_ok) {
                show_main_window(app.handle());
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                let tray_ok = app.state::<TrayAvailable>().0.load(Ordering::Relaxed);
                let close_to_tray = app.state::<Arc<AppState>>().settings.read().unwrap().close_to_tray;
                if tray_ok && close_to_tray {
                    api.prevent_close();
                    let _ = window.hide();
                    // The window is closed for whoever uses it: a remote session it shows
                    // ends here too, instead of going on unseen behind the tray icon
                    let _ = app.emit("hidden-to-tray", ());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_host_config,
            regenerate_password,
            get_settings,
            set_autostart,
            update_settings,
            set_unattended_password,
            get_system_service,
            get_access_log,
            get_access_requests,
            answer_access_request,
            get_internet,
            set_internet,
            internet_proxy,
            internet_link,
            resolve_short_id,
            internet_qr,
            connect_qr,
            clear_access_log,
            disconnect_session,
            set_system_service,
            check_update,
            list_lan_devices,
            install_update,
            clipboard_get,
            clipboard_set,
            clipboard_files,
            clipboard_set_files,
            clipboard_paste_dir,
            localfs::local_list,
            localfs::local_mkdir,
            localfs::local_collect,
            localfs::local_read,
            localfs::local_mkdirs,
            localfs::local_write_begin,
            localfs::local_write,
            localfs::local_write_end
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Mode, String> {
        parse_args(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn parses_server_options() {
        let Ok(Mode::Server(opts)) = parse(&["--server", "--password", "abc", "--port=9000"]) else {
            panic!("expected server mode");
        };
        assert_eq!(opts.password.as_deref(), Some("abc"));
        assert_eq!(opts.port, Some(9000));
    }

    #[test]
    fn defaults_to_gui() {
        assert!(matches!(parse(&[]), Ok(Mode::Gui)));
        assert!(parse(&["--port", "9000"]).is_err());
        assert!(parse(&["--server", "--port", "abc"]).is_err());
        assert!(parse(&["--server", "--password"]).is_err());
    }
}
