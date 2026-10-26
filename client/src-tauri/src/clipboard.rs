//! Shared clipboard (text only), used by the host session and by the viewer.
//!
//! Wire message, both directions: `{"type":"clipboard","text":"..."}`. Each side
//! polls its own clipboard and sends the text when it changes; text received
//! from the other side is written locally and remembered, so it is not sent back.
//!
//! On Linux arboard talks to the X11 clipboard; under GNOME Wayland that is
//! XWayland's, which Mutter keeps in sync with the Wayland one.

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

    /// Current text, `None` if the clipboard is empty, not text, or too long.
    pub fn get_text(&self) -> Option<String> {
        self.with(|c| c.get_text()).filter(|t| !t.is_empty() && t.len() <= MAX_TEXT_LEN)
    }

    pub fn set_text(&self, text: &str) {
        if text.len() <= MAX_TEXT_LEN {
            self.with(|c| c.set_text(text));
        }
    }
}

/// Clipboard state of one remote session.
pub struct ClipboardSync {
    /// Last text either sent or received: not to be sent (again).
    last: Mutex<Option<String>>,
}

impl ClipboardSync {
    /// Starts from the current local text, so it is not pushed on connect.
    pub fn new(clipboard: &SystemClipboard) -> Self {
        Self { last: Mutex::new(clipboard.get_text()) }
    }

    /// Text copied locally since the last call, if any.
    pub fn local_change(&self, clipboard: &SystemClipboard) -> Option<String> {
        let text = clipboard.get_text()?;
        let mut last = self.last.lock().unwrap();
        if last.as_deref() == Some(text.as_str()) {
            return None;
        }
        *last = Some(text.clone());
        Some(text)
    }

    /// Text copied on the other side: becomes the local clipboard.
    pub fn remote_change(&self, clipboard: &SystemClipboard, text: &str) {
        if text.is_empty() || text.len() > MAX_TEXT_LEN {
            return;
        }
        *self.last.lock().unwrap() = Some(text.to_string());
        clipboard.set_text(text);
    }
}
