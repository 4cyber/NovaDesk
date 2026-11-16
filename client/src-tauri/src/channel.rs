//! Release channel: the stable NovaDesk, or the beta built from the `beta` branch
//! (`.github/workflows/beta.yml`, `NOVADESK_CHANNEL=beta` at build time), which
//! installs next to it as "NovaDesk Beta" (`tauri.beta.conf.json`).
//!
//! The two must not step on each other: the beta keeps its own settings and data
//! folders, listens on its own port (the app reads its host's password from
//! `127.0.0.1:<port>`), does not update itself to the stable release and leaves
//! the Windows system service and its agent to the stable app.

pub const BETA: bool = match option_env!("NOVADESK_CHANNEL") {
    // Byte by byte: strings cannot be compared in constants yet
    Some(channel) => matches!(channel.as_bytes(), [b'b', b'e', b't', b'a']),
    None => false,
};
/// Folder name under the config, data and cache folders.
pub const DIR_NAME: &str = if BETA { "novadesk-beta" } else { "novadesk" };
/// Port the host listens on by default (`client/src/channel.ts` has the same).
pub const DEFAULT_PORT: u16 = if BETA { 7870 } else { 7860 };
