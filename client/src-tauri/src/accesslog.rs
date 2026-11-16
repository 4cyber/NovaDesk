//! Access log of the host: who connected, when, from which address, with
//! which password, and the failed attempts. Kept in the config directory
//! (`access-log.json`, readable only by the user) and shown in the app,
//! which can also end a session in progress.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

/// Entries kept (oldest dropped first).
const MAX_ENTRIES: usize = 200;
/// Repeated failures from one address within this many seconds share an entry.
const MERGE_WINDOW_SECS: u64 = 60;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Authenticated: a session (see `end`).
    Connected,
    WrongPassword,
    /// Refused without trying: too many failures.
    LockedOut,
    /// Access request (or, with confirmation on, a right password) refused at the host.
    Rejected,
    /// Nobody at the host answered.
    Unanswered,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Credential {
    Temporary,
    Fixed,
    /// No password: an access request accepted at the host.
    Request,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Entry {
    pub id: u64,
    pub ip: String,
    /// Unix time (seconds) of the attempt or of the start of the session.
    pub time: u64,
    pub outcome: Outcome,
    #[serde(default)]
    pub credential: Option<Credential>,
    /// End of the session; `None` while it runs (or if the host stopped first).
    #[serde(default)]
    pub end: Option<u64>,
    /// File transfer only: no screen, no mouse and keyboard.
    #[serde(default)]
    pub files_only: bool,
    /// Attempts merged into this entry (failures only).
    #[serde(default = "one")]
    pub count: u32,
    /// Session in progress now (not saved).
    #[serde(skip_deserializing, default)]
    pub active: bool,
}

fn one() -> u32 {
    1
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[derive(Default)]
struct Inner {
    entries: VecDeque<Entry>,
    next_id: u64,
    /// Sessions in progress: setting their flag ends them.
    kick: HashMap<u64, watch::Sender<bool>>,
}

pub struct AccessLog {
    inner: Mutex<Inner>,
    path: Option<PathBuf>,
}

impl AccessLog {
    /// Log stored in `path` (`None`: in memory only).
    pub fn open(path: Option<PathBuf>) -> Self {
        let entries: VecDeque<Entry> = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let next_id = entries.iter().map(|e| e.id + 1).max().unwrap_or(1);
        Self { inner: Mutex::new(Inner { entries, next_id, kick: HashMap::new() }), path }
    }

    pub fn default_path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join(crate::channel::DIR_NAME).join("access-log.json"))
    }

    fn push(inner: &mut Inner, entry: Entry) {
        inner.entries.push_back(entry);
        while inner.entries.len() > MAX_ENTRIES {
            inner.entries.pop_front();
        }
    }

    /// A failed attempt; several from the same address close together count once.
    pub fn failure(&self, ip: &str, outcome: Outcome) {
        let mut inner = self.inner.lock().unwrap();
        let time = now();
        let recent = inner
            .entries
            .iter_mut()
            .rev()
            .take(20)
            .find(|e| e.ip == ip && e.outcome == outcome && time.saturating_sub(e.time) < MERGE_WINDOW_SECS);
        if let Some(entry) = recent {
            entry.count += 1;
            entry.time = time;
        } else {
            let id = inner.next_id;
            inner.next_id += 1;
            Self::push(&mut inner, Entry { id, ip: ip.to_string(), time, outcome, credential: None, end: None, files_only: false, count: 1, active: false });
        }
        self.save(&inner);
    }

    /// A session starts: returns its id and a flag set when the host wants it closed.
    pub fn session_started(&self, ip: &str, credential: Credential, files_only: bool) -> (u64, watch::Receiver<bool>) {
        let mut inner = self.inner.lock().unwrap();
        let id = inner.next_id;
        inner.next_id += 1;
        let entry = Entry {
            id,
            ip: ip.to_string(),
            time: now(),
            outcome: Outcome::Connected,
            credential: Some(credential),
            end: None,
            files_only,
            count: 1,
            active: true,
        };
        Self::push(&mut inner, entry);
        let (tx, rx) = watch::channel(false);
        inner.kick.insert(id, tx);
        self.save(&inner);
        (id, rx)
    }

    pub fn session_ended(&self, id: u64) {
        let mut inner = self.inner.lock().unwrap();
        inner.kick.remove(&id);
        if let Some(entry) = inner.entries.iter_mut().find(|e| e.id == id) {
            entry.end = Some(now());
            entry.active = false;
        }
        self.save(&inner);
    }

    /// Asks a session in progress to close; false if it is not running.
    pub fn disconnect(&self, id: u64) -> bool {
        self.inner.lock().unwrap().kick.get(&id).is_some_and(|tx| tx.send(true).is_ok())
    }

    /// Newest first.
    pub fn entries(&self) -> Vec<Entry> {
        self.inner.lock().unwrap().entries.iter().rev().cloned().collect()
    }

    /// Forgets everything except the sessions still running.
    pub fn clear(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.entries.retain(|e| e.active);
        self.save(&inner);
    }

    /// Written atomically, readable only by the user (it lists addresses and times).
    fn save(&self, inner: &Inner) {
        let Some(path) = &self.path else { return };
        let Ok(text) = serde_json::to_string(&inner.entries) else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("json.tmp");
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let written = opts.open(&tmp).and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()));
        if written.is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_failures_and_persistence() {
        let path = std::env::temp_dir().join(format!("novadesk-accesslog-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let log = AccessLog::open(Some(path.clone()));
        log.failure("10.0.0.5", Outcome::WrongPassword);
        log.failure("10.0.0.5", Outcome::WrongPassword);
        log.failure("10.0.0.6", Outcome::WrongPassword);
        let (id, mut kicked) = log.session_started("10.0.0.5", Credential::Fixed, false);

        let entries = log.entries();
        assert_eq!(entries.len(), 3);
        assert!(entries[0].active && entries[0].credential == Some(Credential::Fixed));
        assert_eq!(entries.iter().find(|e| e.ip == "10.0.0.5" && e.outcome == Outcome::WrongPassword).unwrap().count, 2);

        assert!(log.disconnect(id));
        assert!(*kicked.borrow_and_update());
        log.session_ended(id);
        assert!(!log.disconnect(id));
        assert!(log.entries()[0].end.is_some());

        // Reloaded from disk: same entries, none active, new ids continue
        let reloaded = AccessLog::open(Some(path.clone()));
        assert_eq!(reloaded.entries().len(), 3);
        assert!(reloaded.entries().iter().all(|e| !e.active));
        let (new_id, _) = reloaded.session_started("10.0.0.7", Credential::Temporary, true);
        assert!(new_id > id);
        assert!(reloaded.entries()[0].files_only && !reloaded.entries()[1].files_only);
        reloaded.clear();
        assert_eq!(reloaded.entries().len(), 1);
        let _ = std::fs::remove_file(&path);
    }
}
