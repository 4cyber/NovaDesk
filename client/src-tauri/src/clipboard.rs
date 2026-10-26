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

    pub fn set_text(&self, text: &str) {
        if text.len() <= MAX_TEXT_LEN {
            self.with(|c| c.set_text(text));
        }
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

/// Fresh folder for files received to be pasted. They stay there after the
/// session (the clipboard still points at them); folders older than a day are removed.
pub fn paste_dir() -> std::io::Result<PathBuf> {
    let base = std::env::temp_dir().join("novadesk-appunti");
    std::fs::create_dir_all(&base)?;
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
