//! Protocol between the NovaDesk app and the desktop agent started by the
//! system service, over a local named pipe (one per Windows session).
//!
//! The agent runs as SYSTEM inside the user's session and follows the desktop
//! that receives input (the user's, the UAC prompt, the lock screen), so it can
//! capture and control what a normal process cannot. The app sends it input
//! and, while a protected desktop is shown, asks it for frames.
//!
//! Every message: u32 little-endian length of what follows, a kind byte, the payload.
//!   app   -> agent  KIND_JSON  `Request`
//!   agent -> app    KIND_JSON  `Reply`, or KIND_PIXELS for a captured frame:
//!                   width u32, height u32, cursor x i32, cursor y i32 (i32::MIN if unknown), BGRA rows
//! Input requests get no reply; `Capture` and `Status` get exactly one.
//!
//! This file is also compiled into the app (`client/src-tauri/src/agent.rs`).

use std::io::{self, Read, Write};

use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse};
use serde::{Deserialize, Serialize};

pub const KIND_JSON: u8 = 0;
pub const KIND_PIXELS: u8 = 1;

/// Largest request the agent accepts: input and commands are tiny.
pub const MAX_REQUEST: usize = 64 * 1024;
/// Largest reply the app accepts (an 8K BGRA frame is ~133 MB).
pub const MAX_REPLY: usize = 160 * 1024 * 1024;
/// Marks a missing cursor position in a `KIND_PIXELS` header.
pub const NO_CURSOR: i32 = i32::MIN;

pub fn pipe_name(session: u32) -> String {
    format!(r"\\.\pipe\novadesk-agent-{}", session)
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    Input(InputOp),
    /// Next frame of the monitor whose desktop origin is (`x`, `y`), waiting
    /// at most `timeout_ms` for a change.
    Capture { x: i32, y: i32, timeout_ms: u32 },
    Status,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    /// The screen did not change since the last frame sent on this connection.
    Unchanged,
    Status { desktop: String },
    Error { message: String },
}

/// One input action, replayed with enigo on the desktop that receives input.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum InputOp {
    MoveAbs { x: i32, y: i32 },
    MoveRel { dx: i32, dy: i32 },
    Button { button: Button, direction: Direction },
    /// Positive scrolls down (enigo's convention).
    Scroll { amount: i32 },
    Text { text: String },
    Key { key: Key, direction: Direction },
    /// Secure Attention Sequence: only the service itself can send it.
    CtrlAltDel,
}

impl InputOp {
    /// Runs the action with enigo (`CtrlAltDel` is not something enigo can do).
    pub fn apply(&self, enigo: &mut Enigo) {
        let _ = match self {
            InputOp::MoveAbs { x, y } => enigo.move_mouse(*x, *y, Coordinate::Abs),
            InputOp::MoveRel { dx, dy } => enigo.move_mouse(*dx, *dy, Coordinate::Rel),
            InputOp::Button { button, direction } => enigo.button(*button, *direction),
            InputOp::Scroll { amount } => enigo.scroll(*amount, Axis::Vertical),
            InputOp::Text { text } => enigo.text(text),
            InputOp::Key { key, direction } => enigo.key(*key, *direction),
            InputOp::CtrlAltDel => Ok(()),
        };
    }
}

pub fn write_message(w: &mut impl Write, kind: u8, parts: &[&[u8]]) -> io::Result<()> {
    let len: usize = 1 + parts.iter().map(|p| p.len()).sum::<usize>();
    let len = u32::try_from(len).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "messaggio troppo grande"))?;
    let mut head = [0u8; 5];
    head[..4].copy_from_slice(&len.to_le_bytes());
    head[4] = kind;
    w.write_all(&head)?;
    for part in parts {
        w.write_all(part)?;
    }
    w.flush()
}

pub fn write_json<T: Serialize>(w: &mut impl Write, value: &T) -> io::Result<()> {
    let text = serde_json::to_vec(value).map_err(io::Error::other)?;
    write_message(w, KIND_JSON, &[&text])
}

/// Reads one message; anything longer than `max` (or empty) is an error.
pub fn read_message(r: &mut impl Read, max: usize) -> io::Result<(u8, Vec<u8>)> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len == 0 || len > max + 1 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "lunghezza del messaggio non valida"));
    }
    let mut kind = [0u8; 1];
    r.read_exact(&mut kind)?;
    let mut payload = vec![0u8; len - 1];
    r.read_exact(&mut payload)?;
    Ok((kind[0], payload))
}

/// Header of a `KIND_PIXELS` message.
pub fn pixels_header(width: u32, height: u32, cursor: Option<(i32, i32)>) -> [u8; 16] {
    let (cx, cy) = cursor.unwrap_or((NO_CURSOR, NO_CURSOR));
    let mut h = [0u8; 16];
    h[0..4].copy_from_slice(&width.to_le_bytes());
    h[4..8].copy_from_slice(&height.to_le_bytes());
    h[8..12].copy_from_slice(&cx.to_le_bytes());
    h[12..16].copy_from_slice(&cy.to_le_bytes());
    h
}

/// A frame received from the agent.
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub cursor: Option<(i32, i32)>,
    /// BGRA rows, tightly packed.
    pub data: Vec<u8>,
}

/// Splits a `KIND_PIXELS` payload; `None` if the size does not match the header.
pub fn parse_pixels(payload: Vec<u8>) -> Option<Pixels> {
    let word = |i: usize| <[u8; 4]>::try_from(payload.get(i..i + 4)?).ok();
    let width = u32::from_le_bytes(word(0)?);
    let height = u32::from_le_bytes(word(4)?);
    let cx = i32::from_le_bytes(word(8)?);
    let cy = i32::from_le_bytes(word(12)?);
    if (width as usize).checked_mul(height as usize)?.checked_mul(4)? != payload.len() - 16 {
        return None;
    }
    let cursor = (cx != NO_CURSOR && cy != NO_CURSOR).then_some((cx, cy));
    let mut data = payload;
    data.drain(..16);
    Some(Pixels { width, height, cursor, data })
}
