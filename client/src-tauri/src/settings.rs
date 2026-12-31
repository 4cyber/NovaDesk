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
    /// Sessions for files only may download from this PC but not write to it: no
    /// uploads, new folders or pasted files (writing a file into an autostart folder
    /// would be enough to run code at the next login).
    pub files_only_read_only: bool,
    /// Sealed values that do not open here (DPAPI of another user or PC, a damaged
    /// key, a bug): kept as they were and written back untouched by `save`, so that
    /// nothing is lost for good if they open again later (another update, the right
    /// account). Meanwhile the fixed password does not work and the Internet ID in use
    /// is a temporary one.
    #[serde(skip)]
    unreadable_password: Option<String>,
    #[serde(skip)]
    unreadable_internet: Option<String>,
    /// The file is there but could not be read (locked, no permission): never written
    /// over, or the ID, the fixed password and the Internet key in it would be lost.
    #[serde(skip)]
    file_unreadable: bool,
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
            files_only_read_only: false,
            unreadable_password: None,
            unreadable_internet: None,
            file_unreadable: false,
        }
    }
}

fn settings_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join(crate::channel::DIR_NAME).join("settings.json"))
}

/// The secrets of the file (fixed password's hash, Internet key) as they are written
/// there. On Windows they are sealed with DPAPI for this user: a copy of the file
/// (a backup, the disk read from another system, another user of the PC) does not
/// let anyone log in. Programs running as this same user can still unseal them
/// (SECURITY.md). Elsewhere the file stays readable only by its owner (0600).
mod sealed {
    const PREFIX: &str = "dpapi:";

    #[cfg(windows)]
    mod dpapi {
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        use windows::Win32::Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        };
        use windows::core::PCWSTR;

        /// Ties the sealed values to NovaDesk: another program's DPAPI blob does not open here.
        const ENTROPY: &[u8] = b"NovaDesk settings v1";

        fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
            CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 }
        }

        fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
            unsafe {
                let data = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
                let _ = LocalFree(Some(HLOCAL(out.pbData as *mut core::ffi::c_void)));
                data
            }
        }

        pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
            let mut out = CRYPT_INTEGER_BLOB::default();
            let entropy = blob(ENTROPY);
            unsafe { CryptProtectData(&blob(data), PCWSTR::null(), Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out) }.ok()?;
            Some(take(out))
        }

        pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
            let mut out = CRYPT_INTEGER_BLOB::default();
            let entropy = blob(ENTROPY);
            unsafe { CryptUnprotectData(&blob(data), None, Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out) }.ok()?;
            Some(take(out))
        }
    }

    /// As written in the file. Where sealing is not available the value stays as it is.
    pub fn seal(value: &str) -> String {
        #[cfg(windows)]
        {
            use base64::Engine;
            if let Some(sealed) = dpapi::protect(value.as_bytes()) {
                return format!("{}{}", PREFIX, base64::engine::general_purpose::STANDARD.encode(sealed));
            }
            eprintln!("⚠️ [NovaDesk] DPAPI non disponibile: segreti salvati in chiaro");
        }
        value.to_string()
    }

    /// As read from the file: `None` if it was sealed and cannot be opened here
    /// (another user, another PC, a damaged file).
    pub fn open(stored: &str) -> Option<String> {
        let Some(sealed) = stored.strip_prefix(PREFIX) else { return Some(stored.to_string()) };
        #[cfg(windows)]
        {
            use base64::Engine;
            let bytes = base64::engine::general_purpose::STANDARD.decode(sealed).ok()?;
            dpapi::unprotect(&bytes).and_then(|b| String::from_utf8(b).ok())
        }
        #[cfg(not(windows))]
        {
            let _ = sealed;
            None
        }
    }

    /// True if the value is still in clear where it could be sealed.
    pub fn needs_sealing(stored: &str) -> bool {
        cfg!(windows) && !stored.starts_with(PREFIX)
    }
}

impl Settings {
    pub fn load() -> Self {
        let Some(path) = settings_path() else { return Self::default() };
        let mut settings = Self::read_file(&path);
        let reseal = settings.open_secrets();
        if settings.secrets_unreadable() {
            eprintln!("⚠️ [NovaDesk] Password fissa o chiave Internet illeggibili in {}: conservate come sono", path.display());
        }
        // Files from before: sealed right away
        if reseal && let Err(e) = settings.save() {
            eprintln!("⚠️ [NovaDesk] Impostazioni non risalvate: {}", e);
        }
        settings
    }

    /// The settings in `path`. A damaged file is set aside (`.corrotto`) and the copy
    /// `save` keeps next to it (`.bak`) takes its place.
    fn read_file(path: &std::path::Path) -> Self {
        let mut attempts = 0;
        let read = loop {
            match std::fs::read(path) {
                // An antivirus or a backup may hold the file for a moment
                Err(e) if e.kind() != std::io::ErrorKind::NotFound && attempts < 5 => {
                    attempts += 1;
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                other => break other,
            }
        };
        let problem = match read {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(settings) => return settings,
                Err(e) => e.to_string(),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(e) => {
                eprintln!("⚠️ [NovaDesk] Impostazioni illeggibili in {} ({}): non verranno sovrascritte", path.display(), e);
                return Self { file_unreadable: true, ..Self::default() };
            }
        };
        let _ = std::fs::rename(path, path.with_extension("json.corrotto"));
        let backup = std::fs::read(path.with_extension("json.bak")).ok().and_then(|b| serde_json::from_slice(&b).ok());
        eprintln!(
            "⚠️ [NovaDesk] Impostazioni non valide in {} ({}): {}",
            path.display(),
            problem,
            if backup.is_some() { "ripresa l'ultima copia" } else { "uso i valori predefiniti" }
        );
        backup.unwrap_or_default()
    }

    /// Opens the sealed secrets as read from the file. True if some were still in clear
    /// and all of them opened: the file can be written again sealed.
    fn open_secrets(&mut self) -> bool {
        let mut in_clear = false;
        let mut failed = false;
        for (field, unreadable) in [
            (&mut self.unattended_password_hash, &mut self.unreadable_password),
            (&mut self.internet_secret, &mut self.unreadable_internet),
        ] {
            if let Some(stored) = field.take() {
                in_clear |= sealed::needs_sealing(&stored);
                *field = sealed::open(&stored);
                if field.is_none() {
                    failed = true;
                    *unreadable = Some(stored);
                }
            }
        }
        in_clear && !failed
    }

    /// A sealed secret did not open (see `unreadable_password`).
    pub fn secrets_unreadable(&self) -> bool {
        self.unreadable_password.is_some() || self.unreadable_internet.is_some()
    }

    /// What `save` writes: secrets sealed, the ones that did not open as they were.
    fn stored(&self) -> Self {
        let mut stored = self.clone();
        stored.unattended_password_hash = match (&self.unattended_password_hash, &self.unreadable_password) {
            (Some(hash), _) => Some(sealed::seal(hash)),
            (None, kept) => kept.clone(),
        };
        // The key in use meanwhile is a temporary one: the sealed one stays in the file
        stored.internet_secret = match &self.unreadable_internet {
            Some(kept) => Some(kept.clone()),
            None => self.internet_secret.as_deref().map(sealed::seal),
        };
        stored
    }

    /// Writes the file atomically, readable only by the user (it holds a password hash).
    pub fn save(&self) -> Result<(), String> {
        self.save_to(&settings_path().ok_or("cartella di configurazione non trovata")?)
    }

    fn save_to(&self, path: &std::path::Path) -> Result<(), String> {
        if self.file_unreadable {
            return Err(format!("il file {} non si legge: riavvia NovaDesk e riprova", path.display()));
        }
        let dir = path.parent().ok_or("percorso impostazioni non valido")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let text = serde_json::to_string_pretty(&self.stored()).map_err(|e| e.to_string())?;
        Self::write_file(path, &text)?;
        // The same content, never an older one: a removed password must not come back
        Self::write_file(&path.with_extension("json.bak"), &text)
    }

    /// Replaces `path` as a whole: after a power cut there is the old file or the new one.
    fn write_file(path: &std::path::Path, text: &str) -> Result<(), String> {
        let tmp = path.with_extension("json.tmp");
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
            f.sync_all().map_err(|e| e.to_string())?;
        }
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }

    pub fn unattended_enabled(&self) -> bool {
        self.unattended_password_hash.is_some()
    }

    /// Sets (or with `None` removes) the unattended-access password.
    pub fn set_unattended_password(&mut self, password: Option<&str>) -> Result<(), String> {
        self.unattended_password_strong = password.is_some_and(|p| p.chars().count() >= MIN_SERVICE_PASSWORD_LEN);
        // Set or removed on purpose: the old sealed one is no longer wanted
        self.unreadable_password = None;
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

    /// The fixed password (set, changed or removed) of `other`, nothing else.
    pub fn take_password_from(&mut self, other: Self) {
        self.unattended_password_hash = other.unattended_password_hash;
        self.unattended_password_strong = other.unattended_password_strong;
        self.unreadable_password = other.unreadable_password;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_damaged_file_does_not_lose_the_settings() {
        let dir = std::env::temp_dir().join(format!("novadesk-settings-{}", std::process::id()));
        let path = dir.join("settings.json");
        assert!(Settings::read_file(&path).device_id.is_none());
        let saved = Settings { device_id: Some("111-222-333".into()), ..Settings::default() };
        saved.save_to(&path).unwrap();
        // Emptied by a power cut
        std::fs::write(&path, "").unwrap();
        assert_eq!(Settings::read_file(&path).device_id.as_deref(), Some("111-222-333"));
        assert!(dir.join("settings.json.corrotto").exists());
        // There but not readable (here: a folder in its place): not replaced
        let _ = std::fs::remove_file(&path);
        std::fs::create_dir_all(&path).unwrap();
        let settings = Settings::read_file(&path);
        assert!(settings.file_unreadable && settings.save_to(&path).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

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
    fn sealed_secrets_roundtrip() {
        let stored = sealed::seal("$argon2id$v=19$abc");
        assert_eq!(sealed::open(&stored).as_deref(), Some("$argon2id$v=19$abc"));
        // Values written before sealing existed are read as they are
        assert_eq!(sealed::open("0123abcd").as_deref(), Some("0123abcd"));
        #[cfg(windows)]
        assert!(stored.starts_with("dpapi:") && !stored.contains("argon2"));
        // A sealed value that does not open is dropped, not used as it is
        assert_eq!(sealed::open("dpapi:AAAA"), None);
    }

    /// A sealed value that does not open is never lost: written back as it was, even
    /// when a temporary Internet key is in use and the file is saved again.
    #[test]
    fn unreadable_secrets_are_kept() {
        let mut s: Settings = serde_json::from_str(r#"{"unattended_password_hash":"dpapi:AAAA","internet_secret":"dpapi:BBBB","device_id":"111-222-333"}"#).unwrap();
        assert!(!s.open_secrets());
        assert!(s.secrets_unreadable());
        assert!(s.unattended_password_hash.is_none() && s.internet_secret.is_none());
        s.internet_secret = Some("00".repeat(32));
        s.video_codec = false;
        let stored = s.stored();
        assert_eq!(stored.unattended_password_hash.as_deref(), Some("dpapi:AAAA"));
        assert_eq!(stored.internet_secret.as_deref(), Some("dpapi:BBBB"));
        // A new fixed password replaces the unreadable one on purpose
        s.set_unattended_password(Some("una-password-nuova")).unwrap();
        assert_ne!(s.stored().unattended_password_hash.as_deref(), Some("dpapi:AAAA"));
        // Values in clear from before open as they are
        let mut old: Settings = serde_json::from_str(r#"{"internet_secret":"abcd"}"#).unwrap();
        assert_eq!(old.open_secrets(), cfg!(windows));
        assert_eq!(old.internet_secret.as_deref(), Some("abcd"));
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
