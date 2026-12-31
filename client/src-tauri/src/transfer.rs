//! File transfer, host side: browsing the host's folders, receiving files from
//! the viewer (upload) and sending files and folders to it (download).
//!
//! Everything travels in the encrypted channel. Commands and replies are JSON;
//! file contents are `KIND_FILE` messages: transfer id (u32 LE) + bytes.
//!
//!   viewer -> {"type":"fs_list","req":N,"path":"/abs"|null}         (null: home)
//!   host   -> {"type":"fs_list","req":N,"path":..,"parent":..|null,"entries":[{name,dir,size,modified}],"places":[{name,path}]}
//!   viewer -> {"type":"fs_mkdir","req":N,"path":"/abs/new"}
//!   viewer -> {"type":"fs_mkdirs","req":N,"dir":"/abs","rels":["Album","Album/vuota"]}   (folders being sent)
//!   host   -> {"type":"fs_ok","req":N,"path":..} or {"type":"fs_error","req":N,"error":".."}
//!
//!   viewer -> {"type":"fs_paste_dir","req":N}                       (fresh folder for files to paste)
//!   viewer -> {"type":"fs_paste_set","req":N,"paths":["/abs",..]}    (put them on the host's clipboard)
//!
//!   viewer -> {"type":"upload_start","id":N,"dir":"/abs"|"@desktop","name":"rel/path","size":S}
//!   viewer -> KIND_FILE chunks, then {"type":"upload_end","id":N}
//!   host   -> {"type":"upload_done","id":N,"path":..} or {"type":"upload_error","id":N,"error":..}
//!   viewer -> {"type":"upload_cancel","id":N}
//!
//!   viewer -> {"type":"download_start","id":N,"paths":["/abs",..]}
//!   host   -> {"type":"download_list","id":N,"files":[{rel,size}],"dirs":[rel],"total":T}
//!   host   -> for each file: {"type":"download_file","id":N,"index":I}, KIND_FILE chunks,
//!             {"type":"download_file_done","id":N,"index":I,"sha256":HEX}
//!             (or {"type":"download_skip","id":N,"index":I,"error":..}), then {"type":"download_end","id":N}
//!   The viewer checks the SHA-256 of what it wrote (viewers before it ignore the message).
//!   viewer -> {"type":"download_cancel","id":N}
//!
//! `rel` paths use `/` and start with the name of the item that was picked.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use std::sync::Arc;

use crate::clipboard::{paste_dir, ClipboardSync};
use crate::server::{AppState, Outgoing};

/// Bytes of file content per message (well below the WebSocket message limit).
pub const CHUNK_SIZE: usize = 64 * 1024;

/// Suffix of a file being received: renamed to its real name once complete.
const PART_SUFFIX: &str = ".novadesk-part";

/// Folders listed above more entries than this are cut short.
const MAX_ENTRIES: usize = 5000;

/// Maximum files and folders collected in one transfer, so a huge tree cannot exhaust memory.
const MAX_COLLECT_ENTRIES: usize = 100_000;

#[derive(Serialize)]
struct Entry {
    name: String,
    dir: bool,
    size: u64,
    /// Seconds since the Unix epoch, 0 if unknown.
    modified: u64,
}

#[derive(Serialize)]
struct Place {
    name: String,
    path: String,
}

/// Packs a chunk of a transfer for `Outgoing::File` and `KIND_FILE` messages.
pub fn file_payload(id: u32, data: &[u8]) -> Vec<u8> {
    let mut payload = Vec::with_capacity(4 + data.len());
    payload.extend_from_slice(&id.to_le_bytes());
    payload.extend_from_slice(data);
    payload
}

/// Splits a `KIND_FILE` payload into transfer id and bytes.
pub fn split_payload(payload: &[u8]) -> Option<(u32, &[u8])> {
    let id = u32::from_le_bytes(payload.get(..4)?.try_into().ok()?);
    Some((id, &payload[4..]))
}

/// Relative path sent by the viewer, accepted only if it stays inside the
/// target folder (no `..`, no absolute paths, no drive prefixes).
pub fn safe_relative(rel: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in rel.split(['/', '\\']) {
        if part.is_empty() {
            continue;
        }
        // Windows: `file.txt:x` is a hidden stream of `file.txt`, not a file
        if cfg!(windows) && part.contains(':') {
            return None;
        }
        let mut components = Path::new(part).components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(c)), None) => out.push(c),
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

/// `path`, or `name (1).ext`, `name (2).ext`... if it already exists.
pub fn unique_path(path: &Path) -> PathBuf {
    if !path.exists() && !part_path(path).exists() {
        return path.to_path_buf();
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for n in 1.. {
        let candidate = path.with_file_name(format!("{} ({}){}", stem, n, ext));
        if !candidate.exists() && !part_path(&candidate).exists() {
            return candidate;
        }
    }
    unreachable!()
}

pub fn part_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(PART_SUFFIX);
    path.with_file_name(name)
}

const CONFIG_DENIED: &str = "Accesso alla cartella di configurazione di NovaDesk non consentito";

/// Canonicalizes the deepest existing prefix of `path` and appends any remaining components,
/// so paths to files or folders that do not exist yet still resolve symbolic links above them.
fn resolve_path(path: &Path) -> Option<PathBuf> {
    let mut parts: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = path.to_path_buf();
    loop {
        if let Ok(canon) = cur.canonicalize() {
            let mut out = canon;
            for part in parts.into_iter().rev() {
                if part == "." {
                    continue;
                } else if part == ".." {
                    out.pop();
                } else {
                    out.push(part);
                }
            }
            return Some(out);
        }
        let last = cur.components().next_back()?;
        match last {
            Component::Normal(c) => parts.push(c.to_os_string()),
            Component::CurDir => {}
            Component::ParentDir => parts.push("..".into()),
            Component::RootDir | Component::Prefix(_) => return None,
        }
        if !cur.pop() {
            return None;
        }
    }
}

/// NovaDesk's own folders, normal and beta: settings, the downloaded H.264 codec (loaded
/// without checking its hash again), and the webview's data with the fixed passwords
/// saved for other PCs (`com.novadesk.*`, where Tauri keeps it). Not `cache/novadesk`:
/// on Linux the files pasted from the viewer are received there (clipboard.rs).
fn config_dirs() -> Vec<PathBuf> {
    const OURS: [&str; 4] = ["novadesk", "novadesk-beta", "com.novadesk.app", "com.novadesk.beta"];
    const WEBVIEW: [&str; 2] = ["com.novadesk.app", "com.novadesk.beta"];
    let folders = [
        (dirs::config_dir(), &OURS[..]),
        (dirs::data_local_dir(), &OURS[..]),
        (dirs::data_dir(), &OURS[..]),
        (dirs::cache_dir(), &WEBVIEW[..]),
    ];
    let mut dirs: Vec<PathBuf> = folders
        .into_iter()
        .filter_map(|(base, names)| Some((base?, names)))
        .flat_map(|(base, names)| names.iter().map(move |name| base.join(name)))
        .filter_map(|dir| resolve_path(&dir))
        .collect();
    dirs.sort();
    dirs.dedup();
    dirs
}

fn is_within(path: &Path, dir: &Path) -> bool {
    #[cfg(windows)]
    {
        let p = path.to_string_lossy().to_lowercase();
        let d = dir.to_string_lossy().to_lowercase();
        p == d || p.starts_with(&format!("{}\\", d.trim_end_matches('\\')))
    }
    #[cfg(not(windows))]
    {
        path.starts_with(dir)
    }
}

/// True if `path` (after resolving symbolic links) is NovaDesk's config folder or inside it.
pub fn is_config_path(path: &Path) -> bool {
    if is_network_path(path) {
        return true;
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        return true;
    };
    let Some(resolved) = resolve_path(&abs) else { return true };
    config_dirs().iter().any(|cfg| is_within(&resolved, cfg))
}

/// Windows: anything but a full path on a drive (`C:\..`, `\\?\C:\..`): network paths
/// (`\\server\share`, `\\?\UNC\..`, `\??\UNC\..`), devices, relative paths. Just opening a
/// network one makes Windows connect to that server and hand it the user's NTLM hash,
/// and `\??\C:\..` would not be recognized as one of our own folders, so remote requests
/// never touch them. Listing what is good rather than what is bad: Windows has many
/// spellings of the same path.
fn is_network_path(path: &Path) -> bool {
    if !cfg!(windows) {
        return false;
    }
    let s = path.to_string_lossy().replace('/', "\\");
    let b = s.strip_prefix(r"\\?\").unwrap_or(&s).as_bytes();
    !(b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\')
}

fn reject_config_path(path: &Path) -> Result<(), String> {
    // Before anything resolves it: resolving already contacts the server
    if is_network_path(path) {
        return Err("Percorso non ammesso da remoto: serve quello completo su un disco (es. C:\\Cartella)".into());
    }
    if is_config_path(path) { Err(CONFIG_DENIED.into()) } else { Ok(()) }
}

/// Target folder of an upload: an absolute path, or `@desktop` (files dropped on the screen).
fn resolve_dir(dir: &str) -> PathBuf {
    match dir {
        "@desktop" => dirs::desktop_dir()
            .filter(|d| d.is_dir())
            .or_else(dirs::home_dir)
            .unwrap_or_default(),
        _ => PathBuf::from(dir),
    }
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Folders offered as shortcuts: home, the usual user folders, the drives.
fn places() -> Vec<Place> {
    let mut places = Vec::new();
    let mut add = |name: &str, dir: Option<PathBuf>| {
        if let Some(dir) = dir.filter(|d| d.is_dir()) {
            places.push(Place { name: name.to_string(), path: path_string(&dir) });
        }
    };
    add("Home", dirs::home_dir());
    add("Scrivania", dirs::desktop_dir());
    add("Documenti", dirs::document_dir());
    add("Download", dirs::download_dir());
    add("Immagini", dirs::picture_dir());
    #[cfg(windows)]
    for letter in b'A'..=b'Z' {
        let root = format!("{}:\\", letter as char);
        add(&root, Some(PathBuf::from(&root)));
    }
    #[cfg(not(windows))]
    add("Computer", Some(PathBuf::from("/")));
    places
}

/// Contents of a folder: folders first, then files, by name.
pub fn list_dir(path: &Path) -> Result<Value, String> {
    let read = std::fs::read_dir(path).map_err(|e| format!("Impossibile aprire {}: {}", path.display(), e))?;
    let mut entries: Vec<Entry> = read
        .filter_map(|e| e.ok())
        .take(MAX_ENTRIES)
        .filter_map(|e| {
            // Follows links, so a link to a folder opens like a folder
            let meta = std::fs::metadata(e.path()).ok()?;
            Some(Entry {
                name: e.file_name().to_string_lossy().into_owned(),
                dir: meta.is_dir(),
                size: if meta.is_dir() { 0 } else { meta.len() },
                modified: meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs()),
            })
        })
        .collect();
    entries.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(json!({
        "path": path_string(path),
        "parent": path.parent().map(path_string),
        "entries": entries,
        "places": places(),
    }))
}

/// Files and folders under the picked paths, as (relative path, absolute path, size).
/// Top-level picked paths may be symbolic links; symbolic links inside folders are skipped
/// so cycles cannot loop forever.
#[allow(clippy::type_complexity)]
pub fn collect(paths: &[PathBuf]) -> Result<(Vec<(String, PathBuf, u64)>, Vec<String>), String> {
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    let mut stack: Vec<(String, PathBuf, bool)> = paths
        .iter()
        .filter_map(|p| Some((p.file_name()?.to_string_lossy().into_owned(), p.clone(), true)))
        .collect();
    if stack.len() > MAX_COLLECT_ENTRIES {
        return Err(format!("Troppi elementi selezionati (oltre {})", MAX_COLLECT_ENTRIES));
    }
    stack.reverse();
    while let Some((rel, path, top)) = stack.pop() {
        reject_config_path(&path)?;
        let meta = if top { std::fs::metadata(&path) } else { std::fs::symlink_metadata(&path) };
        let Ok(meta) = meta else { continue };
        if !top && meta.file_type().is_symlink() {
            continue;
        }
        if files.len() + dirs.len() >= MAX_COLLECT_ENTRIES {
            return Err(format!("Troppi elementi selezionati (oltre {})", MAX_COLLECT_ENTRIES));
        }
        if meta.is_dir() {
            dirs.push(rel.clone());
            let Ok(read) = std::fs::read_dir(&path) else { continue };
            let mut children = Vec::new();
            for child in read.flatten() {
                let child_path = child.path();
                if std::fs::symlink_metadata(&child_path).is_ok_and(|m| m.file_type().is_symlink()) {
                    continue;
                }
                if files.len() + dirs.len() + stack.len() + children.len() >= MAX_COLLECT_ENTRIES {
                    return Err(format!("Troppi elementi selezionati (oltre {})", MAX_COLLECT_ENTRIES));
                }
                children.push(child);
            }
            children.sort_by_key(|e| std::cmp::Reverse(e.file_name()));
            for child in children {
                let name = child.file_name().to_string_lossy().into_owned();
                stack.push((format!("{}/{}", rel, name), child.path(), false));
            }
        } else if meta.is_file() {
            files.push((rel, path, meta.len()));
        }
        // Anything else (pipes, sockets, devices) has no content to send: opening a pipe
        // would block the transfer for good
    }
    Ok((files, dirs))
}

/// `clipboard_files` message for files copied on the host (`None` if the tree exceeds the limit).
pub fn describe_files(paths: &[PathBuf]) -> Option<Value> {
    let (files, _) = collect(paths).ok()?;
    let items: Vec<Value> = paths
        .iter()
        .map(|p| json!({ "path": path_string(p), "name": p.file_name().map(|n| n.to_string_lossy()), "dir": p.is_dir() }))
        .collect();
    Some(json!({
        "type": "clipboard_files",
        "files": items,
        "count": files.len(),
        "total": files.iter().map(|f| f.2).sum::<u64>(),
    }))
}

struct Upload {
    file: tokio::fs::File,
    part: PathBuf,
    dest: PathBuf,
    size: u64,
    written: u64,
}

/// Transfers of one viewer session.
pub struct Transfers {
    out_tx: mpsc::Sender<Outgoing>,
    /// For pasting files: the host's clipboard and the session's clipboard state.
    state: Arc<AppState>,
    clipboard: Option<Arc<ClipboardSync>>,
    uploads: HashMap<u32, Upload>,
    downloads: HashMap<u32, JoinHandle<()>>,
    /// The viewer may only read (a files-only session with `Settings::files_only_read_only`).
    read_only: bool,
}

impl Transfers {
    pub fn new(out_tx: mpsc::Sender<Outgoing>, state: Arc<AppState>, clipboard: Option<Arc<ClipboardSync>>, read_only: bool) -> Self {
        Self { out_tx, state, clipboard, uploads: HashMap::new(), downloads: HashMap::new(), read_only }
    }

    /// Whether `msg_type` is a file transfer command.
    pub fn handles(msg_type: &str) -> bool {
        msg_type.starts_with("fs_") || msg_type.starts_with("upload_") || msg_type.starts_with("download_")
    }

    async fn reply(&self, msg: Value) {
        let _ = self.out_tx.send(Outgoing::Json(msg.to_string())).await;
    }

    /// Runs one command; `allowed` is the host's file transfer permission.
    pub async fn command(&mut self, val: &Value, allowed: bool) {
        let msg_type = val["type"].as_str().unwrap_or("");
        let id = val["id"].as_u64().unwrap_or(0) as u32;
        let req = val["req"].clone();
        if !allowed {
            let error = "Il trasferimento di file è disattivato su questo PC";
            match msg_type {
                "fs_list" | "fs_mkdir" | "fs_mkdirs" | "fs_paste_dir" | "fs_paste_set" => self.reply(json!({ "type": "fs_error", "req": req, "error": error })).await,
                "upload_start" => self.reply(json!({ "type": "upload_error", "id": id, "error": error })).await,
                "download_start" => self.reply(json!({ "type": "download_end", "id": id, "error": error })).await,
                _ => {}
            }
            return;
        }
        if self.read_only {
            let error = "Su questo PC le sessioni solo file possono solo scaricare";
            match msg_type {
                "fs_mkdir" | "fs_mkdirs" | "fs_paste_dir" | "fs_paste_set" => {
                    return self.reply(json!({ "type": "fs_error", "req": req, "error": error })).await;
                }
                "upload_start" => return self.reply(json!({ "type": "upload_error", "id": id, "error": error })).await,
                _ => {}
            }
        }

        match msg_type {
            "fs_list" => {
                let path = match val["path"].as_str() {
                    Some(p) => PathBuf::from(p),
                    None => dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")),
                };
                let result = tokio::task::spawn_blocking(move || {
                    reject_config_path(&path)?;
                    list_dir(&path)
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
                match result {
                    Ok(mut listing) => {
                        listing["type"] = "fs_list".into();
                        listing["req"] = req;
                        self.reply(listing).await;
                    }
                    Err(error) => self.reply(json!({ "type": "fs_error", "req": req, "error": error })).await,
                }
            }
            "fs_mkdir" => {
                let path = PathBuf::from(val["path"].as_str().unwrap_or(""));
                let reply = if let Err(error) = reject_config_path(&path) {
                    json!({ "type": "fs_error", "req": req, "error": error })
                } else {
                    match tokio::fs::create_dir(&path).await {
                        Ok(()) => json!({ "type": "fs_ok", "req": req, "path": path_string(&path) }),
                        Err(e) => json!({ "type": "fs_error", "req": req, "error": format!("Impossibile creare la cartella: {}", e) }),
                    }
                };
                self.reply(reply).await;
            }
            "fs_mkdirs" => {
                let dir = resolve_dir(val["dir"].as_str().unwrap_or(""));
                let rels: Vec<PathBuf> = val["rels"].as_array().into_iter().flatten().filter_map(|r| r.as_str()).filter_map(safe_relative).collect();
                let result = async {
                    if !dir.is_absolute() || !dir.is_dir() {
                        return Err(format!("Cartella di destinazione non valida: {}", dir.display()));
                    }
                    reject_config_path(&dir)?;
                    for rel in &rels {
                        reject_config_path(&dir.join(rel))?;
                    }
                    for rel in rels {
                        tokio::fs::create_dir_all(dir.join(rel)).await.map_err(|e| format!("Impossibile creare la cartella: {}", e))?;
                    }
                    Ok(())
                }
                .await;
                let reply = match result {
                    Ok(()) => json!({ "type": "fs_ok", "req": req, "path": path_string(&dir) }),
                    Err(error) => json!({ "type": "fs_error", "req": req, "error": error }),
                };
                self.reply(reply).await;
            }
            "fs_paste_dir" | "fs_paste_set" => {
                let reply = match self.paste(msg_type, val).await {
                    Ok(path) => json!({ "type": "fs_ok", "req": req, "path": path }),
                    Err(error) => json!({ "type": "fs_error", "req": req, "error": error }),
                };
                self.reply(reply).await;
            }
            "upload_start" => {
                let dir = resolve_dir(val["dir"].as_str().unwrap_or(""));
                let rel = val["name"].as_str().and_then(safe_relative);
                let size = val["size"].as_u64().unwrap_or(0);
                match self.start_upload(&dir, rel, size).await {
                    Ok(upload) => {
                        self.uploads.insert(id, upload);
                    }
                    Err(error) => self.reply(json!({ "type": "upload_error", "id": id, "error": error })).await,
                }
            }
            "upload_end" => {
                let Some(mut up) = self.uploads.remove(&id) else { return };
                let result = async {
                    up.file.flush().await.map_err(|e| e.to_string())?;
                    drop(up.file);
                    if up.written != up.size {
                        return Err(format!("File incompleto ({} di {} byte)", up.written, up.size));
                    }
                    reject_config_path(&up.part)?;
                    // The name was free at the start; take another one if it got used meanwhile
                    let dest = if up.dest.exists() { unique_path(&up.dest) } else { up.dest.clone() };
                    reject_config_path(&dest)?;
                    tokio::fs::rename(&up.part, &dest).await.map_err(|e| e.to_string())?;
                    Ok(dest)
                }
                .await;
                match result {
                    Ok(dest) => self.reply(json!({ "type": "upload_done", "id": id, "path": path_string(&dest) })).await,
                    Err(error) => {
                        if !is_config_path(&up.part) {
                            let _ = tokio::fs::remove_file(&up.part).await;
                        }
                        self.reply(json!({ "type": "upload_error", "id": id, "error": error })).await;
                    }
                }
            }
            "upload_cancel" => {
                if let Some(up) = self.uploads.remove(&id) {
                    drop(up.file);
                    if !is_config_path(&up.part) {
                        let _ = tokio::fs::remove_file(&up.part).await;
                    }
                }
            }
            "download_start" => {
                let paths: Vec<PathBuf> = val["paths"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|p| p.as_str()).map(PathBuf::from).collect())
                    .unwrap_or_default();
                self.downloads.retain(|_, task| !task.is_finished());
                let task = tokio::spawn(send_files(id, paths, self.out_tx.clone()));
                self.downloads.insert(id, task);
            }
            "download_cancel" => {
                if let Some(task) = self.downloads.remove(&id) {
                    task.abort();
                }
            }
            _ => {}
        }
    }

    /// Pasting files on the host: a folder to receive them, then onto the clipboard.
    async fn paste(&self, msg_type: &str, val: &Value) -> Result<String, String> {
        let clip = self.clipboard.clone().ok_or("Appunti non disponibili")?;
        if !self.state.config.read().unwrap().allow_clipboard {
            return Err("Gli appunti condivisi sono disattivati su questo PC".into());
        }
        if msg_type == "fs_paste_dir" {
            let dir = tokio::task::spawn_blocking(paste_dir).await.map_err(|e| e.to_string())?;
            return dir.map(|d| path_string(&d)).map_err(|e| format!("Impossibile preparare i file: {}", e));
        }
        let paths: Vec<PathBuf> = val["paths"].as_array().into_iter().flatten().filter_map(|p| p.as_str()).map(PathBuf::from).collect();
        let state = self.state.clone();
        let ok = tokio::task::spawn_blocking(move || {
            // Only files received from the viewer (fs_paste_dir)
            !paths.is_empty()
                && paths.iter().all(|p| crate::clipboard::in_paste_area(p))
                && clip.remote_files(&state.clipboard, paths)
        })
        .await
        .unwrap_or(false);
        if ok { Ok(String::new()) } else { Err("Impossibile mettere i file negli appunti".into()) }
    }

    async fn start_upload(&self, dir: &Path, rel: Option<PathBuf>, size: u64) -> Result<Upload, String> {
        let rel = rel.ok_or("Nome di file non valido")?;
        if !dir.is_absolute() || !dir.is_dir() {
            return Err(format!("Cartella di destinazione non valida: {}", dir.display()));
        }
        reject_config_path(dir)?;
        let dest = dir.join(&rel);
        reject_config_path(&dest)?;
        if let Some(parent) = dest.parent() {
            reject_config_path(parent)?;
            tokio::fs::create_dir_all(parent).await.map_err(|e| format!("Impossibile creare {}: {}", parent.display(), e))?;
        }
        let dest = unique_path(&dest);
        let part = part_path(&dest);
        reject_config_path(&dest)?;
        reject_config_path(&part)?;
        let file = tokio::fs::File::create(&part).await.map_err(|e| format!("Impossibile scrivere {}: {}", dest.display(), e))?;
        Ok(Upload { file, part, dest, size, written: 0 })
    }

    /// File content from the viewer (`KIND_FILE` payload).
    pub async fn chunk(&mut self, payload: &[u8]) {
        let Some((id, data)) = split_payload(payload) else { return };
        let Some(up) = self.uploads.get_mut(&id) else { return };
        let result = if up.written + data.len() as u64 > up.size {
            Err("Il file è più grande di quanto annunciato".to_string())
        } else {
            up.file.write_all(data).await.map_err(|e| format!("Errore di scrittura: {}", e))
        };
        match result {
            Ok(()) => up.written += data.len() as u64,
            Err(error) => {
                let up = self.uploads.remove(&id).unwrap();
                drop(up.file);
                if !is_config_path(&up.part) {
                    let _ = tokio::fs::remove_file(&up.part).await;
                }
                self.reply(json!({ "type": "upload_error", "id": id, "error": error })).await;
            }
        }
    }
}

impl Drop for Transfers {
    /// Session over: stop sending and remove half-received files.
    fn drop(&mut self) {
        for task in self.downloads.values() {
            task.abort();
        }
        for up in self.uploads.values() {
            if !is_config_path(&up.part) {
                let _ = std::fs::remove_file(&up.part);
            }
        }
    }
}

/// Lowercase hexadecimal, as the viewer compares digests.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

/// Sends the picked files and folders to the viewer.
async fn send_files(id: u32, paths: Vec<PathBuf>, out_tx: mpsc::Sender<Outgoing>) {
    let send = |msg: Value| {
        let out_tx = out_tx.clone();
        async move { out_tx.send(Outgoing::Json(msg.to_string())).await.is_ok() }
    };
    // Items picked in a listing that is no longer current: say so instead of an empty success
    let Ok((collected, missing)) = tokio::task::spawn_blocking(move || {
        let missing: Vec<String> = paths.iter().filter(|p| std::fs::symlink_metadata(p).is_err()).map(|p| path_string(p)).collect();
        (collect(&paths), missing)
    })
    .await
    else {
        return;
    };
    let (files, dirs) = match collected {
        Ok(res) => res,
        Err(error) => {
            let _ = send(json!({ "type": "download_end", "id": id, "error": error })).await;
            return;
        }
    };
    let total: u64 = files.iter().map(|f| f.2).sum();
    let list: Vec<Value> = files.iter().map(|(rel, _, size)| json!({ "rel": rel, "size": size })).collect();
    if !send(json!({ "type": "download_list", "id": id, "files": list, "dirs": dirs, "total": total })).await {
        return;
    }

    let mut buf = vec![0u8; CHUNK_SIZE];
    for (index, (_, path, _)) in files.iter().enumerate() {
        if let Err(error) = reject_config_path(path) {
            if !send(json!({ "type": "download_skip", "id": id, "index": index, "error": error })).await {
                return;
            }
            continue;
        }
        let mut file = match tokio::fs::File::open(path).await {
            Ok(f) => f,
            Err(e) => {
                let error = format!("Impossibile leggere {}: {}", path.display(), e);
                if !send(json!({ "type": "download_skip", "id": id, "index": index, "error": error })).await {
                    return;
                }
                continue;
            }
        };
        if !send(json!({ "type": "download_file", "id": id, "index": index })).await {
            return;
        }
        let mut hasher = Sha256::new();
        loop {
            let n = match file.read(&mut buf).await {
                Ok(0) => {
                    let sha256 = hex(&hasher.finalize());
                    if !send(json!({ "type": "download_file_done", "id": id, "index": index, "sha256": sha256 })).await {
                        return;
                    }
                    break;
                }
                Ok(n) => n,
                Err(e) => {
                    let error = format!("Errore di lettura di {}: {}", path.display(), e);
                    let _ = send(json!({ "type": "download_skip", "id": id, "index": index, "error": error })).await;
                    break;
                }
            };
            hasher.update(&buf[..n]);
            if out_tx.send(Outgoing::File(file_payload(id, &buf[..n]))).await.is_err() {
                return;
            }
        }
    }
    let end = if missing.is_empty() {
        json!({ "type": "download_end", "id": id })
    } else {
        json!({ "type": "download_end", "id": id, "error": format!("Non trovato sul PC remoto: {}", missing.join(", ")) })
    };
    let _ = send(end).await;
}

#[cfg(test)]
mod read_only_tests {
    use super::*;

    /// A read-only session (files only, `files_only_read_only`) can list but not write.
    #[tokio::test]
    async fn read_only_session_cannot_write() {
        let (tx, mut rx) = mpsc::channel(8);
        let state = crate::server::state_with_settings(crate::settings::Settings::default());
        let mut t = Transfers::new(tx, state, None, true);
        let dir = std::env::temp_dir();
        let next = async |rx: &mut mpsc::Receiver<Outgoing>| match rx.recv().await.unwrap() {
            Outgoing::Json(text) => serde_json::from_str::<Value>(&text).unwrap(),
            _ => panic!("atteso JSON"),
        };
        t.command(&json!({ "type": "upload_start", "id": 1, "dir": dir.to_string_lossy(), "name": "x.txt", "size": 1 }), true).await;
        let r = next(&mut rx).await;
        assert_eq!(r["type"], "upload_error", "{}", r);
        for kind in ["fs_mkdir", "fs_mkdirs", "fs_paste_dir", "fs_paste_set"] {
            t.command(&json!({ "type": kind, "req": 2, "path": dir.join("nuova").to_string_lossy(), "dir": dir.to_string_lossy(), "rels": ["a"], "paths": [] }), true).await;
            let r = next(&mut rx).await;
            assert_eq!(r["type"], "fs_error", "{}: {}", kind, r);
        }
        t.command(&json!({ "type": "fs_list", "req": 3, "path": dir.to_string_lossy() }), true).await;
        assert_eq!(next(&mut rx).await["type"], "fs_list");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_stay_inside() {
        assert_eq!(safe_relative("foto.jpg"), Some(PathBuf::from("foto.jpg")));
        assert_eq!(safe_relative("Viaggio/giorno 1/a.jpg"), Some(PathBuf::from("Viaggio/giorno 1/a.jpg")));
        assert_eq!(safe_relative("a\\b.txt"), Some(PathBuf::from("a/b.txt")));
        for bad in ["", "/", ".", "./", "..", "../x", "a/../../x"] {
            assert_eq!(safe_relative(bad), None, "{bad}");
        }
        // A leading slash is dropped: the path stays inside the target folder
        assert_eq!(safe_relative("/etc/passwd"), Some(PathBuf::from("etc/passwd")));
    }

    #[test]
    fn names_are_made_unique() {
        let dir = std::env::temp_dir().join(format!("novadesk-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("nota.txt");
        assert_eq!(unique_path(&path), path);
        std::fs::write(&path, "x").unwrap();
        assert_eq!(unique_path(&path), dir.join("nota (1).txt"));
        std::fs::write(part_path(&dir.join("nota (1).txt")), "x").unwrap();
        assert_eq!(unique_path(&path), dir.join("nota (2).txt"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn folders_are_collected_recursively() {
        let dir = std::env::temp_dir().join(format!("novadesk-collect-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Album/vuota")).unwrap();
        std::fs::write(dir.join("Album/b.txt"), "bb").unwrap();
        std::fs::write(dir.join("Album/a.txt"), "a").unwrap();
        std::fs::write(dir.join("solo.txt"), "123").unwrap();
        let (files, dirs) = collect(&[dir.join("Album"), dir.join("solo.txt")]).unwrap();
        let files: Vec<_> = files.iter().map(|(rel, _, size)| (rel.as_str(), *size)).collect();
        assert_eq!(files, [("Album/a.txt", 1), ("Album/b.txt", 2), ("solo.txt", 3)]);
        assert_eq!(dirs, ["Album", "Album/vuota"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn collect_skips_nested_symlinks_and_follows_picked_ones() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("novadesk-symlink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Album")).unwrap();
        std::fs::write(dir.join("Album/a.txt"), "a").unwrap();
        // Circular link back to the parent folder and a nested file link
        symlink(&dir, dir.join("Album/ciclo")).unwrap();
        symlink(dir.join("Album/a.txt"), dir.join("Album/copia.txt")).unwrap();
        // Top-level link picked explicitly by the user
        symlink(dir.join("Album"), dir.join("scelto")).unwrap();

        let (files, dirs) = collect(&[dir.join("Album")]).unwrap();
        let files: Vec<_> = files.iter().map(|(rel, _, size)| (rel.as_str(), *size)).collect();
        assert_eq!(files, [("Album/a.txt", 1)]);
        assert_eq!(dirs, ["Album"]);

        let (files, dirs) = collect(&[dir.join("scelto")]).unwrap();
        let files: Vec<_> = files.iter().map(|(rel, _, size)| (rel.as_str(), *size)).collect();
        assert_eq!(files, [("scelto/a.txt", 1)]);
        assert_eq!(dirs, ["scelto"]);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn payload_roundtrip() {
        let p = file_payload(7, b"ciao");
        assert_eq!(split_payload(&p), Some((7, &b"ciao"[..])));
        assert_eq!(split_payload(&[1, 2]), None);
    }

    #[test]
    fn network_paths_are_refused_on_windows() {
        for p in [r"\\attaccante\share", "//attaccante/share", r"\\?\UNC\attaccante\share", r"\\.\pipe\x", r"\\?\GLOBALROOT\Device",
            r"\??\UNC\attaccante\share", "/??/UNC/attaccante/share", r"\??\C:\Users\a", "NUL", "C:relativo", r"\Users\a", ""] {
            assert_eq!(is_network_path(Path::new(p)), cfg!(windows), "{}", p);
        }
        assert!(!is_network_path(Path::new(r"\\?\C:\Users\a")));
        assert!(!is_network_path(Path::new(r"C:\Users\a")));
        assert!(!is_network_path(Path::new("C:/Users/a")));
        assert!(!is_network_path(Path::new(r"C:\")));
        assert_eq!(is_network_path(Path::new("/home/a")), cfg!(windows));
        assert_eq!(safe_relative("foto.txt:nascosto").is_none(), cfg!(windows));
    }

    #[test]
    fn config_folder_is_refused() {
        let Some(base) = dirs::config_dir() else { return };
        let cfg = base.join(crate::channel::DIR_NAME);
        assert!(is_config_path(&cfg));
        assert!(is_config_path(&cfg.join("settings.json")));
        assert!(is_config_path(&cfg.join("nuova/sottocartella.txt")));
        assert!(!is_config_path(&base.join("altra-app/settings.json")));
        // The downloaded codec and the webview's saved passwords too; the paste folder is not
        if let Some(local) = dirs::data_local_dir() {
            assert!(is_config_path(&local.join("novadesk/codec/libopenh264.so")));
            assert!(is_config_path(&local.join("com.novadesk.app/EBWebView/Local Storage")));
        }
        if let Ok(paste) = crate::clipboard::paste_dir() {
            assert!(!is_config_path(&paste.join("foto.jpg")));
            let _ = std::fs::remove_dir(&paste);
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let tmp = std::env::temp_dir().join(format!("novadesk-cfg-link-{}", std::process::id()));
            let _ = std::fs::remove_file(&tmp);
            if cfg.exists() && symlink(&cfg, &tmp).is_ok() {
                assert!(is_config_path(&tmp));
                assert!(is_config_path(&tmp.join("settings.json")));
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }
}
