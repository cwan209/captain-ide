//! Terminal connections (TECH_DESIGN §9.1): after `hello` (mode=terminal) and `attach`, binary
//! frames `[type: u8][len: u32 BE][bytes]`, one connection per open terminal.

use crate::error::{CaptainError, ErrorCode};
use crate::frame::MAX_FRAME_BYTES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalFrameType {
    /// daemon → client: serialized screen to start from.
    Snapshot = 1,
    /// daemon → client: raw pty output.
    Output = 2,
    /// client → daemon: keystrokes.
    Input = 3,
    /// client → daemon: cols u16 BE, rows u16 BE.
    Resize = 4,
    /// either side: close cleanly. Empty payload.
    Detach = 5,
    /// daemon → client: frames dropped for this slow client; re-attach for a fresh snapshot.
    Lagged = 6,
    /// daemon → client: the run ended. Payload is UTF-8 JSON `{state, exitCode}`.
    Ended = 7,
    /// client → daemon (1.26.0), after an attach with `credit`: u32 BE bytes the client is done
    /// with and may be sent again.
    Credit = 8,
}

impl TerminalFrameType {
    pub const ALL: [Self; 8] = [
        Self::Snapshot,
        Self::Output,
        Self::Input,
        Self::Resize,
        Self::Detach,
        Self::Lagged,
        Self::Ended,
        Self::Credit,
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Snapshot => "snapshot",
            Self::Output => "output",
            Self::Input => "input",
            Self::Resize => "resize",
            Self::Detach => "detach",
            Self::Lagged => "lagged",
            Self::Ended => "ended",
            Self::Credit => "credit",
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|t| *t as u8 == code)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalFrame {
    pub kind: TerminalFrameType,
    pub payload: Vec<u8>,
}

pub fn encode_terminal_frame(
    kind: TerminalFrameType,
    payload: &[u8],
) -> Result<Vec<u8>, CaptainError> {
    let len = u32::try_from(payload.len())
        .ok()
        .filter(|l| *l as usize <= MAX_FRAME_BYTES)
        .ok_or_else(|| CaptainError::new(ErrorCode::Validation, "terminal frame is too large"))?;
    let mut out = Vec::with_capacity(5 + payload.len());
    out.push(kind as u8);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

#[must_use]
pub fn encode_resize(cols: u16, rows: u16) -> Vec<u8> {
    let mut out = vec![TerminalFrameType::Resize as u8, 0, 0, 0, 4];
    out.extend_from_slice(&cols.to_be_bytes());
    out.extend_from_slice(&rows.to_be_bytes());
    out
}

#[must_use]
pub fn encode_credit(bytes: u32) -> Vec<u8> {
    let mut out = vec![TerminalFrameType::Credit as u8, 0, 0, 0, 4];
    out.extend_from_slice(&bytes.to_be_bytes());
    out
}

pub fn decode_credit(payload: &[u8]) -> Result<u32, CaptainError> {
    match payload {
        [a, b, c, d] => Ok(u32::from_be_bytes([*a, *b, *c, *d])),
        _ => Err(CaptainError::new(
            ErrorCode::Validation,
            "credit payload must be 4 bytes",
        )),
    }
}

pub fn decode_resize(payload: &[u8]) -> Result<(u16, u16), CaptainError> {
    match payload {
        [c0, c1, r0, r1] => Ok((
            u16::from_be_bytes([*c0, *c1]),
            u16::from_be_bytes([*r0, *r1]),
        )),
        _ => Err(CaptainError::new(
            ErrorCode::Validation,
            "resize payload must be 4 bytes",
        )),
    }
}

#[derive(Debug, Default)]
pub struct TerminalFrameDecoder {
    buf: Vec<u8>,
}

impl TerminalFrameDecoder {
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<TerminalFrame>, CaptainError> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let [code, l0, l1, l2, l3, ..] = self.buf[..] {
            let kind = TerminalFrameType::from_code(code).ok_or_else(|| {
                CaptainError::new(
                    ErrorCode::Validation,
                    format!("unknown terminal frame type {code}"),
                )
            })?;
            let len = u32::from_be_bytes([l0, l1, l2, l3]) as usize;
            if len > MAX_FRAME_BYTES {
                return Err(CaptainError::new(
                    ErrorCode::Validation,
                    "terminal frame is too large",
                ));
            }
            if self.buf.len() < 5 + len {
                break;
            }
            let payload = self.buf.drain(..5 + len).skip(5).collect();
            out.push(TerminalFrame { kind, payload });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip_byte_by_byte() {
        let mut bytes =
            encode_terminal_frame(TerminalFrameType::Output, "中文\x1b[0m".as_bytes()).unwrap();
        bytes.extend(encode_resize(120, 40));
        bytes.extend(encode_terminal_frame(TerminalFrameType::Detach, &[]).unwrap());
        bytes.extend(encode_credit(70_000));
        let mut d = TerminalFrameDecoder::default();
        let mut got = Vec::new();
        for b in &bytes {
            got.extend(d.push(&[*b]).unwrap());
        }
        assert_eq!(got.len(), 4);
        assert_eq!(decode_credit(&got[3].payload).unwrap(), 70_000);
        assert!(decode_credit(&[1, 2]).is_err());
        assert_eq!(got[0].payload, "中文\x1b[0m".as_bytes());
        assert_eq!(decode_resize(&got[1].payload).unwrap(), (120, 40));
        assert_eq!(got[2].kind, TerminalFrameType::Detach);
    }

    #[test]
    fn unknown_type_is_an_error() {
        assert!(
            TerminalFrameDecoder::default()
                .push(&[99, 0, 0, 0, 0])
                .is_err()
        );
    }
}
