//! Shared clipboard, used by the host session and by the viewer.
//!
//! Text, both directions: `{"type":"clipboard","text":"..."}`. Each side polls
//! its own clipboard and sends the text when it changes; text received from the
//! other side is written locally and remembered, so it is not sent back.
//!
//! Files: they travel only when they are pasted (see transfer.rs). Files copied
//! on the host are announced with `{"type":"clipboard_files","files":[..],"total":T}`;
//! the viewer downloads them into a `paste_dir()` and puts them on its clipboard.
//! Files pasted on the host (Ctrl+V in the viewer) are uploaded into a host
//! `paste_dir()`, then put on the host's clipboard before the keys are sent.
//!
//! On Linux arboard talks to the X11 clipboard; under GNOME Wayland that is
//! XWayland's, which Mutter keeps in sync with the Wayland one.

use std::path::PathBuf;
use std::sync::Mutex;

/// Longer texts are not synchronized (a whole file copied by mistake...).
pub const MAX_TEXT_LEN: usize = 1 << 20;

/// How often the clipboard is checked for changes.
pub const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);

/// The system clipboard, opened on first use. On X11 the copied text is served
/// by arboard's background thread, which lives as long as this handle.
#[derive(Default)]
pub struct SystemClipboard(Mutex<Option<arboard::Clipboard>>);

impl SystemClipboard {
    fn with<R>(&self, f: impl FnOnce(&mut arboard::Clipboard) -> Result<R, arboard::Error>) -> Option<R> {
        let mut guard = self.0.lock().unwrap();
        if guard.is_none() {
            *guard = arboard::Clipboard::new()
                .map_err(|e| eprintln!("⚠️ [NovaDesk Appunti] Appunti non disponibili: {}", e))
                .ok();
        }
        f(guard.as_mut()?).ok()
    }

    /// Copied files and folders, `None` if the clipboard holds something else.
    pub fn get_files(&self) -> Option<Vec<PathBuf>> {
        self.with(|c| c.get().file_list()).filter(|f| !f.is_empty())
    }

    /// Puts files on the clipboard, as a file manager's "Copy" does.
    pub fn set_files(&self, paths: &[PathBuf]) -> bool {
        self.with(|c| c.set().file_list(paths)).is_some()
    }

    /// Current text, `None` if the clipboard is empty, not text, or too long.
    /// Copied files are not text: their paths are not shared as such.
    pub fn get_text(&self) -> Option<String> {
        if self.get_files().is_some() {
            return None;
        }
        self.with(|c| c.get_text()).filter(|t| !t.is_empty() && t.len() <= MAX_TEXT_LEN)
    }

    /// False if the text could not be written. On Windows another program may hold
    /// the clipboard open for a moment (clipboard history, the app that just copied):
    /// arboard waits only ~25 ms for it, so a few more attempts follow.
    pub fn set_text(&self, text: &str) -> bool {
        if text.len() > MAX_TEXT_LEN {
            return false;
        }
        for attempt in 0..4 {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
            match self.with(|c| Ok(c.set_text(text))) {
                Some(Ok(())) => return true,
                Some(Err(e)) => eprintln!("⚠️ [NovaDesk Appunti] Testo non scritto negli appunti: {}", e),
                None => return false,
            }
        }
        false
    }

    fn get(&self) -> Option<Content> {
        match self.get_files() {
            Some(files) => Some(Content::Files(files)),
            None => self.get_text().map(Content::Text),
        }
    }
}

/// What the clipboard holds, as far as sharing is concerned.
#[derive(Clone, PartialEq, Debug)]
pub enum Content {
    Text(String),
    Files(Vec<PathBuf>),
}

/// Clipboard state of one remote session.
pub struct ClipboardSync {
    /// Last content either sent or received: not to be sent (again).
    last: Mutex<Option<Content>>,
}

impl ClipboardSync {
    /// Starts from the current local content, so it is not pushed on connect.
    pub fn new(clipboard: &SystemClipboard) -> Self {
        Self { last: Mutex::new(clipboard.get()) }
    }

    /// Content copied locally since the last call, if any.
    pub fn local_change(&self, clipboard: &SystemClipboard) -> Option<Content> {
        let content = clipboard.get()?;
        let mut last = self.last.lock().unwrap();
        if last.as_ref() == Some(&content) {
            return None;
        }
        *last = Some(content.clone());
        Some(content)
    }

    /// Text copied on the other side: becomes the local clipboard.
    pub fn remote_change(&self, clipboard: &SystemClipboard, text: &str) {
        if text.is_empty() || text.len() > MAX_TEXT_LEN {
            return;
        }
        *self.last.lock().unwrap() = Some(Content::Text(text.to_string()));
        clipboard.set_text(text);
    }

    /// Files copied on the other side, already received here: become the local clipboard.
    pub fn remote_files(&self, clipboard: &SystemClipboard, paths: Vec<PathBuf>) -> bool {
        let ok = clipboard.set_files(&paths);
        if ok {
            *self.last.lock().unwrap() = Some(Content::Files(paths));
        }
        ok
    }
}

/// Parent of the paste folders, private to this user. On Linux /tmp is shared
/// by every user: whoever created `/tmp/novadesk-appunti` first would own it and
/// could read or swap the files, so it lives in the user's cache folder instead.
fn paste_base() -> std::io::Result<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let cache = dirs::cache_dir().ok_or_else(|| std::io::Error::other("cartella cache non trovata"))?;
        let base = cache.join(crate::channel::DIR_NAME).join("appunti");
        std::fs::create_dir_all(&base)?;
        let meta = std::fs::symlink_metadata(&base)?;
        if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } {
            return Err(std::io::Error::other(format!("{} non appartiene a questo utente", base.display())));
        }
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700))?;
        Ok(base)
    }
    #[cfg(not(target_os = "linux"))]
    {
        // %TEMP% is already per user on Windows
        let base = std::env::temp_dir().join(format!("{}-appunti", crate::channel::DIR_NAME));
        std::fs::create_dir_all(&base)?;
        Ok(base)
    }
}

/// True if `path` is inside the paste folders (after resolving links): files
/// put on the clipboard on behalf of the other side must come from there.
pub fn in_paste_area(path: &std::path::Path) -> bool {
    let (Ok(base), Ok(path)) = (paste_base().and_then(|b| b.canonicalize()), path.canonicalize()) else { return false };
    path != base && path.starts_with(&base)
}

/// Fresh folder for files received to be pasted. They stay there after the
/// session (the clipboard still points at them); folders older than a day are removed.
pub fn paste_dir() -> std::io::Result<PathBuf> {
    let base = paste_base()?;
    if let Ok(read) = std::fs::read_dir(&base) {
        for entry in read.flatten() {
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > std::time::Duration::from_secs(24 * 3600));
            if old {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = base.join(format!("{:x}", stamp));
    std::fs::create_dir(&dir)?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_received_files_go_on_the_clipboard() {
        let dir = paste_dir().unwrap();
        let file = dir.join("nota.txt");
        std::fs::write(&file, "x").unwrap();
        assert!(in_paste_area(&file));
        assert!(in_paste_area(&dir));
        // Outside, or climbing out with `..`
        assert!(!in_paste_area(&std::env::current_exe().unwrap()));
        assert!(!in_paste_area(&dir.join("..").join("..")));
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.parent().unwrap()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
