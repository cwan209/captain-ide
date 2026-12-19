//! The daemon's half of a checkpoint (§11, TS `domains/captain/checkpoint.ts`): what is true in
//! the database, so Captain's note only has to carry what the database can't (intentions,
//! promises, half-made plans).

use std::path::{Path, PathBuf};

use captain_core::{
    Ask, AskKind, AskListParams, AskState, Checkpoint, Core, TaskNode, TaskTreeParams,
};
use captain_protocol::CaptainError;
use sha2::{Digest, Sha256};

use crate::clock::ms_from_iso;
use crate::run_control::short_id;

/// Decisions older than this are in earlier checkpoints already.
const DECISION_WINDOW_MS: i64 = 48 * 3_600_000;
const MAX_LINES: usize = 40;

fn first_line(s: &str, max: usize) -> String {
    let line = s.split('\n').next().unwrap_or_default();
    if line.chars().count() > max {
        let cut: String = line.chars().take(max - 1).collect();
        format!("{cut}…")
    } else {
        line.to_owned()
    }
}

fn tree_lines(nodes: &[TaskNode]) -> Vec<String> {
    let top: Vec<&TaskNode> = nodes
        .iter()
        .filter(|n| n.task.parent_id.is_none())
        .collect();
    if top.is_empty() {
        return vec!["(no tasks)".to_owned()];
    }
    top.iter()
        .take(MAX_LINES)
        .map(|n| {
            let b = &n.badges;
            let extra: Vec<String> = [
                (b.total > 0).then(|| format!("{}/{} done", b.done, b.total)),
                (b.running > 0).then(|| format!("{} running", b.running)),
                (b.failed > 0).then(|| format!("{} failed", b.failed)),
                (b.asks_for_user > 0).then(|| format!("{} asks for the person", b.asks_for_user)),
            ]
            .into_iter()
            .flatten()
            .collect();
            let tail = if extra.is_empty() {
                String::new()
            } else {
                format!(" ({})", extra.join(", "))
            };
            format!(
                "- {} [{}] {}{tail}",
                short_id(&n.task.id),
                n.display_state,
                first_line(&n.task.title, 160)
            )
        })
        .collect()
}

fn ask_line(a: &Ask) -> String {
    let on = a
        .task_id
        .as_deref()
        .map_or_else(String::new, |t| format!(" on {}", short_id(t)));
    format!(
        "- {} {} → {}{on}: {}",
        short_id(&a.id),
        a.kind,
        a.route_to,
        first_line(&a.body, 160)
    )
}

/// Deterministic: same state, same digest. Decisions = questions the person (or a leader)
/// answered, the "store only" step towards decisions in the wiki (#27).
pub fn build_digest(core: &Core, note: &str, now_iso: &str) -> Result<String, CaptainError> {
    let tree = core.task_tree(&TaskTreeParams {
        depth: Some(1),
        ..TaskTreeParams::default()
    })?;
    let open = core
        .ask_list(&AskListParams {
            state: Some(AskState::Open),
            limit: Some(200),
            ..AskListParams::default()
        })?
        .items;
    let since = ms_from_iso(now_iso).unwrap_or(0) - DECISION_WINDOW_MS;
    let decided: Vec<Ask> = core
        .ask_list(&AskListParams {
            state: Some(AskState::Answered),
            limit: Some(200),
            ..AskListParams::default()
        })?
        .items
        .into_iter()
        .filter(|a| {
            a.kind != AskKind::Permission
                && a.answer.is_some()
                && a.answered_at
                    .as_deref()
                    .and_then(ms_from_iso)
                    .is_some_and(|t| t >= since)
        })
        .collect();
    let mut out = vec![
        format!("# Captain checkpoint {now_iso}"),
        String::new(),
        "## Captain's note".to_owned(),
        note.trim().to_owned(),
        String::new(),
        "## Top-level tasks".to_owned(),
    ];
    out.extend(tree_lines(&tree.nodes));
    out.push(String::new());
    out.push(format!("## Open asks ({})", open.len()));
    if open.is_empty() {
        out.push("(none)".to_owned());
    } else {
        out.extend(open.iter().take(MAX_LINES).map(ask_line));
    }
    out.push(String::new());
    out.push("## Decisions in the last 48 h".to_owned());
    if decided.is_empty() {
        out.push("(none)".to_owned());
    } else {
        out.extend(decided.iter().take(MAX_LINES).map(|a| {
            format!(
                "- {} → {}",
                first_line(&a.body, 160),
                first_line(a.answer.as_deref().unwrap_or_default(), 160)
            )
        }));
    }
    out.push(String::new());
    Ok(out.join("\n"))
}

/// What a fresh Captain session is told first (`capi captain prime`). Empty with no checkpoint.
#[must_use]
pub fn prime_text(checkpoint: Option<&Checkpoint>, last_from_person: Option<&str>) -> String {
    let Some(cp) = checkpoint else {
        return String::new();
    };
    [
        format!(
            "[system] You are continuing from Captain checkpoint {} ({}).",
            short_id(&cp.id),
            cp.created_at
        ),
        "An earlier Captain session wrote it before ending; the task tree and asks below were true then.".to_owned(),
        "Check `capi task tree --json` and `capi ask list --state open --json` for what changed since.".to_owned(),
        // Without a date the note reads as current however old it is: a question from days ago
        // came back in every fresh session.
        format!(
            "The person last wrote to you {}.",
            last_from_person.map_or_else(|| "never".to_owned(), |t| format!("at {t}"))
        ),
        "Do not ask again what an open ask already asks. Drop note items the person has not engaged with.".to_owned(),
        String::new(),
        cp.digest.clone(),
    ]
    .join("\n")
}

/// The first `n` bytes as lowercase hex.
pub(crate) fn hex_prefix(bytes: &[u8], n: usize) -> String {
    use std::fmt::Write;
    bytes.iter().take(n).fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// The snapshot directory of a workspace: `<basename>-<sha256 prefix>` (§5.7).
#[must_use]
pub fn snapshot_dir(home: &Path, workspace: &str) -> PathBuf {
    let base = Path::new(workspace)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let hash = Sha256::digest(workspace.as_bytes());
    let hex = hex_prefix(&hash, 4);
    home.join("snapshots").join(format!("{base}-{hex}"))
}

/// Files a checkpoint leaves outside the repo (§5.7, §22.9): the digest, for people and the
/// future wiki, and `tasks.json`, the whole tree in a stable order so snapshots diff well.
pub fn write_checkpoint_files(
    core: &Core,
    home: &Path,
    workspace: &str,
    checkpoint: &Checkpoint,
) -> Result<Vec<String>, CaptainError> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let internal =
        |e: std::io::Error| CaptainError::new(captain_protocol::ErrorCode::Internal, e.to_string());
    let dir = snapshot_dir(home, workspace);
    let cps = dir.join("checkpoints");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&cps)
        .map_err(internal)?;
    let write = |path: &Path, data: &[u8]| -> Result<(), CaptainError> {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .map_err(internal)?;
        f.write_all(data).map_err(internal)
    };
    let digest_path = cps.join(format!("{}.md", checkpoint.created_at.replace(':', "-")));
    write(&digest_path, checkpoint.digest.as_bytes())?;
    let tree = core.task_tree(&TaskTreeParams {
        depth: Some(32),
        include_archived: Some(true),
        ..TaskTreeParams::default()
    })?;
    let mut nodes = tree.nodes;
    nodes.sort_by(|a, b| a.task.id.cmp(&b.task.id));
    let body =
        serde_json::to_string_pretty(&serde_json::json!({ "nodes": nodes, "deps": tree.deps }))
            .map_err(|e| CaptainError::new(captain_protocol::ErrorCode::Internal, e.to_string()))?;
    let tasks_path = dir.join("tasks.json");
    write(&tasks_path, format!("{body}\n").as_bytes())?;
    Ok(vec![
        digest_path.display().to_string(),
        tasks_path.display().to_string(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prime_is_empty_without_a_checkpoint_and_dates_the_note() {
        assert_eq!(prime_text(None, None), "");
        let cp = Checkpoint {
            id: "ck_0123456789abcdef0123456789abcdef".into(),
            created_at: "2026-12-18T00:00:00.000Z".into(),
            run_id: None,
            note: "n".into(),
            digest: "# digest".into(),
            rotate: true,
        };
        let t = prime_text(Some(&cp), None);
        assert!(t.starts_with("[system] You are continuing from Captain checkpoint ck_89abcdef"));
        assert!(t.contains("The person last wrote to you never."));
        assert!(t.ends_with("# digest"));
    }

    #[test]
    fn first_line_cuts_long_lines() {
        assert_eq!(first_line("ab\ncd", 160), "ab");
        assert_eq!(first_line("abcdef", 4), "abc…");
    }

    #[test]
    fn snapshot_dir_is_named_by_workspace() {
        let d = snapshot_dir(Path::new("/h"), "/repos/x");
        let name = d
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        assert!(name.starts_with("x-") && name.len() == 10, "{name}");
    }
}
