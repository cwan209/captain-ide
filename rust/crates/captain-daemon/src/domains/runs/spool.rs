//! Hook signals `capi hook` spooled while the daemon was unreachable (§7.2 step 4; TS
//! `domains/runs/spool.ts`). A lost Stop would leave a drain waiting forever, so they are replayed
//! before reconciliation and before anything else is served.

use std::path::Path;

use serde::Deserialize;
use serde_json::Value;

use crate::clock::ms_from_iso;

/// One line of `<spool>/<runId>.jsonl`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpoolLine {
    pub run_id: String,
    pub event: String,
    pub payload: Value,
    pub at: String,
}

fn valid(l: &SpoolLine) -> bool {
    captain_protocol::Id::parse_kind(&l.run_id, captain_protocol::IdKind::Run).is_ok()
        && !l.event.is_empty()
        && l.event.len() <= 64
        && ms_from_iso(&l.at).is_some()
}

/// Every valid line in time order; the files are deleted afterwards. Torn or bad lines (a hook
/// killed mid-append) are skipped.
pub fn take_spool(dir: &Path) -> Vec<SpoolLine> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let files: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .collect();
    let mut lines = Vec::new();
    for f in &files {
        let Ok(text) = std::fs::read_to_string(f) else {
            continue;
        };
        for raw in text.lines().filter(|l| !l.trim().is_empty()) {
            match serde_json::from_str::<SpoolLine>(raw) {
                Ok(l) if valid(&l) => lines.push(l),
                _ => tracing::warn!(file = %f.display(), "bad spool line skipped"),
            }
        }
    }
    lines.sort_by(|a, b| a.at.cmp(&b.at));
    for f in &files {
        let _ = std::fs::remove_file(f);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_come_back_in_time_order_and_files_go() {
        let dir = tempfile::tempdir().unwrap();
        let a = r#"{"runId":"r_0000000000000000000000000000000a","event":"Stop","payload":{},"at":"2026-12-18T10:00:02.000Z"}"#;
        let b = r#"{"runId":"r_0000000000000000000000000000000b","event":"SessionStart","payload":{"x":1},"at":"2026-12-18T10:00:01.000Z"}"#;
        std::fs::write(dir.path().join("a.jsonl"), format!("{a}\n{{\"torn")).unwrap();
        std::fs::write(dir.path().join("b.jsonl"), format!("{b}\n")).unwrap();
        let lines = take_spool(dir.path());
        assert_eq!(
            lines.iter().map(|l| l.event.as_str()).collect::<Vec<_>>(),
            ["SessionStart", "Stop"]
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
