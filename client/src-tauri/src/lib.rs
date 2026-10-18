use std::sync::Arc;
use tauri::State;

pub mod input;
#[cfg(target_os = "linux")]
pub mod screencast;
pub mod server;
use server::{AppState, HostConfig, create_initial_state, start_server, generate_password};

#[tauri::command]
fn get_host_config(state: State<Arc<AppState>>) -> HostConfig {
    state.config.read().unwrap().clone()
}

#[tauri::command]
fn regenerate_password(state: State<Arc<AppState>>) -> String {
    let new_pass = generate_password();
    state.config.write().unwrap().password = new_pass.clone();
    new_pass
}

const USAGE: &str = "\
NovaDesk Ultra

Uso:
  novadesk                       Avvia l'app con interfaccia grafica
  novadesk --server [opzioni]    Avvia solo il server host, senza interfaccia

Opzioni (--server):
  --password <pw>   Password fissa (default: variabile NOVADESK_PASSWORD, altrimenti casuale)
  --port <porta>    Porta HTTP/WebSocket (default: 7860)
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

/// Runs only the HTTP + WebSocket host, without the Tauri window.
fn run_server(opts: ServerOptions) {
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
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

    // Start background HTTP + WebSocket server on port 7860
    tauri::async_runtime::spawn(async move {
        start_server(server_state).await;
    });

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(app_state)
        .invoke_handler(tauri::generate_handler![
            get_host_config,
            regenerate_password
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
