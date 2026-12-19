//! Client <-> server frames on the Unix socket: `[kind u8][len u32 BE][payload]`.
//! The client stays thin: raw input bytes up, finished screen bytes down.

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};

pub const HELLO: u8 = 1;
pub const INPUT: u8 = 2;
pub const RESIZE: u8 = 3;
/// One JSON [`crate::control::Request`]; the server answers with `CONTROL_REPLY` and closes.
pub const CONTROL: u8 = 4;
pub const OUTPUT: u8 = 10;
pub const EXIT: u8 = 11;
pub const CONTROL_REPLY: u8 = 12;

const MAX_FRAME: usize = 16 * 1024 * 1024;

/// The largest terminal side a client may ask for, as in the daemon's attach schema: a screen
/// allocates cols x rows cells, so an unbounded size from a client could exhaust memory.
pub const MAX_SIZE: u16 = 1000;

/// A client-provided size, clamped to `1..=MAX_SIZE` on each side.
#[must_use]
pub fn clamp_size(cols: u16, rows: u16) -> (u16, u16) {
    (cols.clamp(1, MAX_SIZE), rows.clamp(1, MAX_SIZE))
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct Hello {
    pub cols: u16,
    pub rows: u16,
    /// Outer terminal colours as `(r, g, b)`, when it answered OSC 10/11.
    pub fg: Option<(u8, u8, u8)>,
    pub bg: Option<(u8, u8, u8)>,
    /// Command for the first pane when the session is new; empty = login shell.
    pub argv: Vec<String>,
    /// Layout of the first window when the session is new; wins over `argv`.
    #[serde(default)]
    pub layout: Option<crate::control::LayoutSpec>,
    pub cwd: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy)]
pub struct Resize {
    pub cols: u16,
    pub rows: u16,
}

pub fn write_frame<W: Write>(w: &mut W, kind: u8, payload: &[u8]) -> io::Result<()> {
    let len = u32::try_from(payload.len()).map_err(|_| io::Error::other("frame too large"))?;
    let mut head = [0u8; 5];
    head[0] = kind;
    head[1..].copy_from_slice(&len.to_be_bytes());
    w.write_all(&head)?;
    w.write_all(payload)?;
    w.flush()
}

pub fn read_frame<R: Read>(r: &mut R) -> io::Result<(u8, Vec<u8>)> {
    let mut head = [0u8; 5];
    r.read_exact(&mut head)?;
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::other("frame too large"));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    Ok((head[0], buf))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_roundtrip() -> io::Result<()> {
        let mut buf = Vec::new();
        write_frame(&mut buf, INPUT, b"hi")?;
        let (k, p) = read_frame(&mut &buf[..])?;
        assert_eq!((k, p.as_slice()), (INPUT, &b"hi"[..]));
        Ok(())
    }
}
