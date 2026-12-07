//! Persistent settings, stored as JSON in the user's config directory
//! (`~/.config/novadesk/settings.json`, `%APPDATA%\novadesk\settings.json`).
//! Autostart is not stored here: the OS entry managed by the autostart plugin
//! is the source of truth.

use std::path::PathBuf;

use argon2::password_hash::{PasswordHasher, SaltString};
use argon2::Argon2;
use serde::{Deserialize, Serialize};

/// Minimum length of the unattended-access password.
pub const MIN_PASSWORD_LEN: usize = 8;
/// Minimum length while the Windows system service is on: a session then
/// reaches the lock screen and the UAC prompt too.
pub const MIN_SERVICE_PASSWORD_LEN: usize = 12;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// When started at login (`--minimized`), stay in the tray instead of opening the window.
    pub start_minimized: bool,
    /// Closing the window hides it to the tray: the host stays reachable.
    pub close_to_tray: bool,
    /// Argon2 hash (PHC string) of the fixed password for unattended access.
    pub unattended_password_hash: Option<String>,
    /// The fixed password is at least `MIN_SERVICE_PASSWORD_LEN` characters long.
    pub unattended_password_strong: bool,
    /// Announce this computer on the local network (mDNS) so other NovaDesk apps list it.
    pub lan_visible: bool,
    /// NovaDesk ID of this computer, generated on first start.
    pub device_id: Option<String>,
    /// Reachable over the Internet (internet.rs); off: LAN only.
    pub internet_enabled: bool,
    /// Persistent iroh key (hex), created when Internet access is first turned
    /// on: its public half is the Internet ID. Same protection as the password hash.
    pub internet_secret: Option<String>,
    /// Relay of one's own (`None`: n0's free public relays).
    pub relay_url: Option<String>,
    /// Viewers without a password may ask to come in (approval.rs).
    pub allow_access_requests: bool,
    /// Someone at the host must accept every connection, also with a password.
    pub confirm_every_connection: bool,
    /// Send the screen as H.264 video with Cisco's OpenH264, downloaded on first use
    /// (video.rs). Cisco's license asks that users can turn it off and on again.
    pub video_codec: bool,
    /// Serve the browser client at `http://<IP>:7860` (WebApp.tsx). Off by default:
    /// the page travels in plain HTTP, and someone in control of the network could
    /// change it before it reaches the browser (SECURITY.md).
    pub web_client: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            start_minimized: false,
            close_to_tray: true,
            unattended_password_hash: None,
            unattended_password_strong: false,
            lan_visible: true,
            device_id: None,
            internet_enabled: false,
            internet_secret: None,
            relay_url: None,
            allow_access_requests: true,
            confirm_every_connection: false,
            video_codec: true,
            web_client: false,
        }
    }
}

fn settings_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join(crate::channel::DIR_NAME).join("settings.json"))
}

impl Settings {
    pub fn load() -> Self {
        let Some(path) = settings_path() else { return Self::default() };
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                eprintln!("⚠️ [NovaDesk] Impostazioni non valide in {} ({}), uso i valori predefiniti", path.display(), e);
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    /// Writes the file atomically, readable only by the user (it holds a password hash).
    pub fn save(&self) -> Result<(), String> {
        let path = settings_path().ok_or("cartella di configurazione non trovata")?;
        let dir = path.parent().ok_or("percorso impostazioni non valido")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        {
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            use std::io::Write;
            let mut f = opts.open(&tmp).map_err(|e| e.to_string())?;
            f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
        }
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }

    pub fn unattended_enabled(&self) -> bool {
        self.unattended_password_hash.is_some()
    }

    /// Sets (or with `None` removes) the unattended-access password.
    pub fn set_unattended_password(&mut self, password: Option<&str>) -> Result<(), String> {
        self.unattended_password_strong = password.is_some_and(|p| p.chars().count() >= MIN_SERVICE_PASSWORD_LEN);
        self.unattended_password_hash = match password {
            None => None,
            Some(p) if p.chars().count() < MIN_PASSWORD_LEN => {
                return Err(format!("La password deve avere almeno {} caratteri", MIN_PASSWORD_LEN));
            }
            Some(p) => {
                // ThreadRng is a CSPRNG seeded from the OS
                let salt_bytes: [u8; 16] = rand::random();
                let salt = SaltString::encode_b64(&salt_bytes).map_err(|e| e.to_string())?;
                let hash = Argon2::default()
                    .hash_password(p.as_bytes(), &salt)
                    .map_err(|e| e.to_string())?;
                Some(hash.to_string())
            }
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unattended_password_roundtrip() {
        let mut s = Settings::default();
        assert!(s.set_unattended_password(Some("corta")).is_err());
        s.set_unattended_password(Some("una-password-lunga")).unwrap();
        let hash = s.unattended_password_hash.clone().unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert!(!hash.contains("una-password-lunga"));
        assert!(s.unattended_password_strong);
        s.set_unattended_password(Some("otto-car")).unwrap();
        assert!(!s.unattended_password_strong);
        // The viewer recomputes this hash during the key exchange (secure.rs)
        assert!(crate::secure::UnattendedSecret::from_phc(&hash).is_some());
        s.set_unattended_password(None).unwrap();
        assert!(!s.unattended_enabled());
    }

    #[test]
    fn missing_fields_use_defaults() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert!(s.close_to_tray);
        assert!(!s.start_minimized);
        assert!(s.unattended_password_hash.is_none());
    }
}

#[cfg(test)]
mod manual {
    /// Writes settings with an unattended password to $XDG_CONFIG_HOME (manual server tests):
    /// `XDG_CONFIG_HOME=/tmp/x NOVADESK_TEST_PW=... cargo test --lib write_test_settings -- --ignored`
    #[test]
    #[ignore]
    fn write_test_settings() {
        let pw = std::env::var("NOVADESK_TEST_PW").unwrap();
        let mut s = super::Settings::default();
        s.set_unattended_password(Some(&pw)).unwrap();
        s.save().unwrap();
    }
}
