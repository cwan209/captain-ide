//! One byte range of a run's output.log (§5.3; TS `domains/runs/logRead.ts`), base64 so split
//! UTF-8 sequences and raw control bytes survive the JSON wire.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use base64::Engine;
use captain_protocol::{CaptainError, ErrorCode};
use serde::Serialize;

pub const DEFAULT_LIMIT: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogChunk {
    pub data: String,
    pub offset: u64,
    pub next_offset: u64,
    pub size: u64,
    pub eof: bool,
}

/// A missing log (cleaned up, never started) reads as empty.
pub fn read_log_chunk(path: &Path, offset: u64, limit: u64) -> Result<LogChunk, CaptainError> {
    let io = |e: std::io::Error| {
        CaptainError::new(ErrorCode::Internal, format!("read {}: {e}", path.display()))
    };
    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LogChunk {
                data: String::new(),
                offset,
                next_offset: offset,
                size: 0,
                eof: true,
            });
        }
        Err(e) => return Err(io(e)),
    };
    let size = f.metadata().map_err(io)?.len();
    let start = offset.min(size);
    let len = limit.min(size - start);
    f.seek(SeekFrom::Start(start)).map_err(io)?;
    let mut buf = Vec::new();
    f.take(len).read_to_end(&mut buf).map_err(io)?;
    let next = start + buf.len() as u64;
    Ok(LogChunk {
        data: base64::engine::general_purpose::STANDARD.encode(&buf),
        offset: start,
        next_offset: next,
        size,
        eof: next >= size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ranges_and_missing_logs() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("output.log");
        assert_eq!(read_log_chunk(&p, 5, 10).unwrap().next_offset, 5);
        std::fs::write(&p, b"hello world").unwrap();
        let c = read_log_chunk(&p, 6, 3).unwrap();
        assert_eq!((c.offset, c.next_offset, c.size, c.eof), (6, 9, 11, false));
        assert_eq!(c.data, "d29y");
        let end = read_log_chunk(&p, 99, 3).unwrap();
        assert_eq!((end.offset, end.eof, end.data.as_str()), (11, true, ""));
    }
}
