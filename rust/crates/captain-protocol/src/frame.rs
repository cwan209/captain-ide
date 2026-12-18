//! Length-prefixed JSON frames: `[len: u32 big-endian][len bytes of UTF-8 JSON]`.

use serde::Serialize;
use serde_json::Value;

use crate::error::{CaptainError, ErrorCode};

pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

pub fn encode_frame<T: Serialize + ?Sized>(message: &T) -> Result<Vec<u8>, CaptainError> {
    let body = serde_json::to_vec(message)
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("encode frame: {e}")))?;
    if body.len() > MAX_FRAME_BYTES {
        return Err(CaptainError::new(
            ErrorCode::Validation,
            format!("frame of {} bytes exceeds {MAX_FRAME_BYTES}", body.len()),
        ));
    }
    let len = u32::try_from(body.len())
        .map_err(|_| CaptainError::new(ErrorCode::Validation, "frame too large"))?;
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

/// Incremental decoder: feed whatever chunks the socket delivers, take complete messages (parsed
/// JSON, not yet schema-validated). An error means the stream can't be resynchronised: close it.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
}

impl FrameDecoder {
    pub fn feed(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
    }

    /// The next complete message. Reading one at a time lets a terminal connection switch to
    /// binary frames right after `attach` (see [`FrameDecoder::take_rest`]).
    pub fn next_message(&mut self) -> Result<Option<Value>, CaptainError> {
        let Some(len) = self
            .buf
            .get(..4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
        else {
            return Ok(None);
        };
        let len = len as usize;
        if len > MAX_FRAME_BYTES {
            return Err(CaptainError::new(
                ErrorCode::Validation,
                format!("incoming frame of {len} bytes exceeds {MAX_FRAME_BYTES}"),
            ));
        }
        if self.buf.len() < 4 + len {
            return Ok(None);
        }
        let body: Vec<u8> = self.buf.drain(..4 + len).skip(4).collect();
        serde_json::from_slice(&body)
            .map(Some)
            .map_err(|_| CaptainError::new(ErrorCode::Validation, "frame is not valid UTF-8 JSON"))
    }

    /// Hand over the unread bytes and stop decoding (the connection switches framing).
    pub fn take_rest(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.buf)
    }

    #[must_use]
    pub fn pending(&self) -> usize {
        self.buf.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn round_trips_across_split_chunks() {
        let a = encode_frame(&json!({"t": "hello", "n": "中文"})).unwrap();
        let b = encode_frame(&json!([1, 2])).unwrap();
        let all = [a, b].concat();
        let mut d = FrameDecoder::default();
        let mut got = Vec::new();
        for chunk in all.chunks(3) {
            d.feed(chunk);
            while let Some(m) = d.next_message().unwrap() {
                got.push(m);
            }
        }
        assert_eq!(got, vec![json!({"t": "hello", "n": "中文"}), json!([1, 2])]);
        assert_eq!(d.pending(), 0);
    }

    #[test]
    fn rejects_oversized_and_garbage() {
        let mut d = FrameDecoder::default();
        d.feed(&u32::MAX.to_be_bytes());
        assert!(d.next_message().is_err());
        let mut d = FrameDecoder::default();
        d.feed(&[0, 0, 0, 2, b'{', 0xff]);
        assert!(d.next_message().is_err());
    }
}
