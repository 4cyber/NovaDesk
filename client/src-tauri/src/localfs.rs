//! Local disk access for the viewer's file transfers (desktop app): the
//! "Questo PC" side of the file manager, reading files being sent and writing
//! files being received. Same listing and safety rules as the host (transfer.rs).

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::ipc::{InvokeBody, Request, Response};
use tauri::State;

use crate::transfer::{collect, list_dir, part_path, safe_relative, unique_path};

struct Incoming {
    file: std::fs::File,
    part: PathBuf,
    dest: PathBuf,
    /// Size announced by the host: anything else is a broken transfer.
    size: u64,
    written: u64,
    /// SHA-256 of the bytes written, checked against the host's.
    hasher: Sha256,
}

/// Files being received, by token.
#[derive(Default)]
pub struct LocalWrites {
    next: Mutex<u32>,
    open: Mutex<HashMap<u32, Incoming>>,
}

fn target_dir(dir: &str) -> Result<PathBuf, String> {
    let dir = PathBuf::from(dir);
    if dir.is_absolute() && dir.is_dir() {
        Ok(dir)
    } else {
        Err(format!("Cartella non valida: {}", dir.display()))
    }
}

/// A folder of this computer (`None`: home).
#[tauri::command]
pub async fn local_list(path: Option<String>) -> Result<Value, String> {
    let path = path.map(PathBuf::from).or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("/"));
    tauri::async_runtime::spawn_blocking(move || list_dir(&path)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn local_mkdir(path: String) -> Result<(), String> {
    std::fs::create_dir(&path).map_err(|e| format!("Impossibile creare la cartella: {}", e))
}

/// Files and folders under the picked paths, to send them.
#[tauri::command]
pub async fn local_collect(paths: Vec<String>) -> Result<Value, String> {
    let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    let (files, dirs) = tauri::async_runtime::spawn_blocking(move || collect(&paths)).await.map_err(|e| e.to_string())??;
    let files: Vec<Value> = files
        .into_iter()
        .map(|(rel, path, size)| json!({ "rel": rel, "path": path.to_string_lossy(), "size": size }))
        .collect();
    Ok(json!({ "files": files, "dirs": dirs }))
}

/// Part of a file being sent, as raw bytes.
#[tauri::command]
pub async fn local_read(path: String, offset: u64, length: u32) -> Result<Response, String> {
    let mut file = std::fs::File::open(&path).map_err(|e| format!("Impossibile leggere {}: {}", path, e))?;
    file.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
    let mut buf = Vec::with_capacity(length as usize);
    file.take(length as u64).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    Ok(Response::new(buf))
}

#[tauri::command]
pub async fn local_mkdirs(dir: String, rels: Vec<String>) -> Result<(), String> {
    let dir = target_dir(&dir)?;
    for rel in rels.iter().filter_map(|r| safe_relative(r)) {
        std::fs::create_dir_all(dir.join(rel)).map_err(|e| format!("Impossibile creare la cartella: {}", e))?;
    }
    Ok(())
}

/// Starts receiving `rel` (`size` bytes) into `dir`; the file keeps a temporary name until complete.
#[tauri::command]
pub async fn local_write_begin(writes: State<'_, LocalWrites>, dir: String, rel: String, size: u64) -> Result<u32, String> {
    let rel = safe_relative(&rel).ok_or("Nome di file non valido")?;
    let dest = target_dir(&dir)?.join(rel);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Impossibile creare {}: {}", parent.display(), e))?;
    }
    let dest = unique_path(&dest);
    let part = part_path(&dest);
    let file = std::fs::File::create(&part).map_err(|e| format!("Impossibile scrivere {}: {}", dest.display(), e))?;
    let token = {
        let mut next = writes.next.lock().unwrap();
        *next += 1;
        *next
    };
    writes.open.lock().unwrap().insert(token, Incoming { file, part, dest, size, written: 0, hasher: Sha256::new() });
    Ok(token)
}

/// Appends the raw request body to the file of the `x-token` header.
#[tauri::command]
pub async fn local_write(writes: State<'_, LocalWrites>, request: Request<'_>) -> Result<(), String> {
    let token: u32 = request
        .headers()
        .get("x-token")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .ok_or("Trasferimento sconosciuto")?;
    let InvokeBody::Raw(data) = request.body() else { return Err("Dati non validi".into()) };
    // Length the webview meant to send: catches a body altered on the way to Rust
    let sent: Option<usize> = request.headers().get("x-len").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok());
    if let Some(sent) = sent
        && sent != data.len()
    {
        return Err(format!("Dati arrivati diversi da quelli inviati ({} byte invece di {})", data.len(), sent));
    }
    let mut open = writes.open.lock().unwrap();
    let incoming = open.get_mut(&token).ok_or("Trasferimento sconosciuto")?;
    if incoming.written + data.len() as u64 > incoming.size {
        return Err(format!("File più grande del previsto ({} byte)", incoming.size));
    }
    incoming.file.write_all(data).map_err(|e| format!("Errore di scrittura: {}", e))?;
    incoming.written += data.len() as u64;
    incoming.hasher.update(data);
    Ok(())
}

/// Completes (`ok`) or discards the file; returns where it was saved.
/// `sha256`: digest computed by the host while sending (hosts before it send none).
#[tauri::command]
pub async fn local_write_end(
    writes: State<'_, LocalWrites>,
    token: u32,
    ok: bool,
    sha256: Option<String>,
) -> Result<String, String> {
    let incoming = writes.open.lock().unwrap().remove(&token).ok_or("Trasferimento sconosciuto")?;
    let Incoming { file, part, dest, size, written, hasher } = incoming;
    let flushed = file.sync_all();
    drop(file);
    let corrupted = ok && written == size && sha256.is_some_and(|h| !h.eq_ignore_ascii_case(&crate::transfer::hex(&hasher.finalize())));
    if corrupted {
        let _ = std::fs::remove_file(&part);
        return Err("File arrivato diverso dall'originale (controllo SHA-256): scartato".into());
    }
    if !ok || flushed.is_err() || written != size {
        let _ = std::fs::remove_file(&part);
        flushed.map_err(|e| e.to_string())?;
        if ok {
            return Err(format!("File incompleto ({} di {} byte)", written, size));
        }
        return Ok(String::new());
    }
    let dest = if dest.exists() { unique_path(&dest) } else { dest };
    std::fs::rename(&part, &dest).map_err(|e| e.to_string())?;
    Ok(dest.to_string_lossy().into_owned())
}
