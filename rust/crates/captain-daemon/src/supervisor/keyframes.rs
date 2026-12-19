//! Replay keyframes (TECH_DESIGN §5.3), ported from runs/keyframes.ts: every few minutes a live
//! run's screen is serialized next to its log, at the exact log byte offset it stands for, so a
//! replay seeks from the nearest one instead of re-feeding the whole log. Layout:
//! `<log without .log>.kf/` holding one `<offset>.ans` per keyframe and `index.jsonl`, one line
//! per keyframe, appended after its file is in place. Same files as the TS daemon.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const KEYFRAME_INDEX: &str = "index.jsonl";
pub const DEFAULT_KEYFRAME_EVERY_MS: u64 = 5 * 60_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyframeMeta {
    pub offset: u64,
    pub cols: u16,
    pub rows: u16,
    pub taken_at: String,
    pub file: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keyframe {
    pub offset: u64,
    pub cols: u16,
    pub rows: u16,
    pub taken_at: String,
    /// Serialized screen: written to a fresh terminal of cols × rows, it redraws the screen.
    pub data: String,
}

/// A screen at a log offset, ready to store.
#[derive(Debug, Clone)]
pub struct ScreenAtOffset {
    pub data: String,
    pub offset: u64,
    pub cols: u16,
    pub rows: u16,
}

/// `runs/<id>/output.log` → `runs/<id>/output.kf`.
#[must_use]
pub fn keyframe_dir_of(log_path: &Path) -> PathBuf {
    let s = log_path.to_string_lossy();
    PathBuf::from(format!("{}.kf", s.strip_suffix(".log").unwrap_or(&s)))
}

fn valid(m: &KeyframeMeta) -> bool {
    m.cols > 0
        && m.rows > 0
        && m.file
            .strip_suffix(".ans")
            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
}

/// Keyframes by offset, ascending. A torn last line (a crash mid-append) or junk is skipped.
pub fn list_keyframes(dir: &Path) -> std::io::Result<Vec<KeyframeMeta>> {
    let text = match std::fs::read_to_string(dir.join(KEYFRAME_INDEX)) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut by_offset = BTreeMap::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        if let Ok(m) = serde_json::from_str::<KeyframeMeta>(line)
            && valid(&m)
        {
            by_offset.insert(m.offset, m);
        }
    }
    Ok(by_offset.into_values().collect())
}

/// The keyframe nearest at or before byte `at`; `None` when there is none or its file is gone.
pub fn read_keyframe(dir: &Path, at: u64) -> std::io::Result<Option<Keyframe>> {
    let Some(best) = list_keyframes(dir)?.into_iter().rfind(|k| k.offset <= at) else {
        return Ok(None);
    };
    match std::fs::read_to_string(dir.join(&best.file)) {
        Ok(data) => Ok(Some(Keyframe {
            offset: best.offset,
            cols: best.cols,
            rows: best.rows,
            taken_at: best.taken_at,
            data,
        })),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Store one keyframe: data file first (via rename), then its index line.
pub fn write_keyframe(
    dir: &Path,
    shot: &ScreenAtOffset,
    taken_at: &str,
) -> std::io::Result<KeyframeMeta> {
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let file = format!("{:012}.ans", shot.offset);
    let tmp = dir.join(format!("{file}.tmp"));
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?
        .write_all(shot.data.as_bytes())?;
    std::fs::rename(&tmp, dir.join(&file))?;
    let meta = KeyframeMeta {
        offset: shot.offset,
        cols: shot.cols,
        rows: shot.rows,
        taken_at: taken_at.to_owned(),
        file,
    };
    let mut line = serde_json::to_string(&meta).map_err(std::io::Error::other)?;
    line.push('\n');
    std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(dir.join(KEYFRAME_INDEX))?
        .write_all(line.as_bytes())?;
    Ok(meta)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_list_read_and_skip_junk() {
        let dir = tempfile::tempdir().unwrap();
        let kf = keyframe_dir_of(&dir.path().join("output.log"));
        assert!(kf.ends_with("output.kf"));
        assert_eq!(list_keyframes(&kf).unwrap(), vec![]);
        for off in [100u64, 10] {
            let shot = ScreenAtOffset {
                data: format!("at {off}"),
                offset: off,
                cols: 80,
                rows: 24,
            };
            write_keyframe(&kf, &shot, "2026-12-18T00:00:00.000Z").unwrap();
        }
        // A torn line from a crash mid-append.
        std::fs::OpenOptions::new()
            .append(true)
            .open(kf.join(KEYFRAME_INDEX))
            .unwrap()
            .write_all(b"{\"offset\":5,\"co")
            .unwrap();
        let list = list_keyframes(&kf).unwrap();
        assert_eq!(
            list.iter().map(|k| k.offset).collect::<Vec<_>>(),
            vec![10, 100]
        );
        assert_eq!(list[0].file, "000000000010.ans");
        assert_eq!(read_keyframe(&kf, 99).unwrap().unwrap().data, "at 10");
        assert_eq!(read_keyframe(&kf, 100).unwrap().unwrap().data, "at 100");
        assert_eq!(read_keyframe(&kf, 9).unwrap(), None);
        let raw = std::fs::read_to_string(kf.join(KEYFRAME_INDEX)).unwrap();
        assert!(raw.contains("\"takenAt\""));
    }
}
