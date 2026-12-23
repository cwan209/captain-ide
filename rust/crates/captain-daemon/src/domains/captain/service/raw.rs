//! The raw transcript of a Captain run, for the terminal view.

use std::path::Path;

use captain_core::RunRole;
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::Captain;

/// Bytes of a run log the raw view reads from the end; older lines are reported as truncated.
const RAW_TAIL_BYTES: u64 = 4 * 1024 * 1024;

/// The last `max` bytes of a file and whether it was cut, or `None` when it can't be read.
async fn read_tail(path: &Path, max: u64) -> Option<(String, bool)> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let mut f = tokio::fs::File::open(path).await.ok()?;
    let size = f.metadata().await.ok()?.len();
    let from = size.saturating_sub(max);
    f.seek(std::io::SeekFrom::Start(from)).await.ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).await.ok()?;
    Some((String::from_utf8_lossy(&buf).into_owned(), from > 0))
}

impl Captain {
    /// The raw stream-json events of a Captain run, from its log (the dock's escape hatch).
    pub async fn raw(
        &self,
        run_id: Option<&str>,
        limit: Option<usize>,
    ) -> Result<Value, CaptainError> {
        let current = self.lock().run_id.clone();
        let id = match run_id.map(str::to_owned).or(current) {
            Some(id) => Some(id),
            None => self
                .store
                .query(captain_core::Core::captain_latest_run)?
                .map(|r| r.id),
        };
        let Some(id) = id else {
            return Ok(json!({ "runId": null, "events": [], "truncated": false }));
        };
        let run = self.runs.get(&id)?;
        if run.role != RunRole::Captain {
            return Err(CaptainError::new(
                ErrorCode::Validation,
                format!("{id} is not a Captain run"),
            ));
        }
        let path = self.runs.run_dir(&run.id).join("output.log");
        let Some((text, truncated)) = read_tail(&path, RAW_TAIL_BYTES).await else {
            return Ok(json!({ "runId": run.id, "events": [], "truncated": false }));
        };
        let mut lines: Vec<&str> = text.split('\n').collect();
        let offset = usize::from(truncated);
        if truncated && !lines.is_empty() {
            lines.remove(0); // probably cut in the middle
        }
        let mut events: Vec<Value> = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            let t = line.trim();
            if !t.starts_with('{') {
                continue;
            }
            if let Ok(data) = serde_json::from_str::<Value>(t) {
                // Line numbers as TS counts them: after dropping the cut first line.
                let _ = offset;
                events.push(json!({ "line": i, "data": data }));
            }
        }
        let limit = limit.unwrap_or(500);
        let over = events.len() > limit;
        let events: Vec<Value> = events.split_off(events.len().saturating_sub(limit));
        Ok(json!({ "runId": run.id, "events": events, "truncated": truncated || over }))
    }
}
