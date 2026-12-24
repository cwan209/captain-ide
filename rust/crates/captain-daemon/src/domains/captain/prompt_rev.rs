//! A resumed Claude session keeps the system prompt it started with: `--append-system-prompt` on
//! `--resume` is ignored (Mac mini 12/21, Claude 2.1.353, checked with a secret word only the
//! prompt held). So when Captain's instructions change (an upgrade, a reply-language switch), a
//! resumed session would follow the old ones until a checkpoint rotates it. Instead it is handed
//! the current text once, with its next input. The same goes for an edit to the task-sizing
//! skill, which the instructions carry. `captain-prompt.json` remembers which session has which
//! text, across daemon restarts.

use std::path::{Path, PathBuf};

use captain_adapters::role_prompt::{TaskLanguage, role_prompt};
use captain_adapters::{AgentRole, RunPolicy};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::checkpoint::hex_prefix;

/// The instructions a Captain session started now would get: what launch.rs passes as
/// `--append-system-prompt` for this policy.
#[must_use]
pub fn captain_prompt(p: &RunPolicy) -> String {
    let base = role_prompt(
        AgentRole::Captain,
        None,
        TaskLanguage::Other,
        p.reply_language,
    );
    match &p.append_prompt {
        Some(extra) => format!("{base}\n\n{extra}"),
        None => base,
    }
}

#[must_use]
pub fn prompt_hash(text: &str) -> String {
    hex_prefix(&Sha256::digest(text.as_bytes()), 8)
}

fn file(home: &Path) -> PathBuf {
    home.join("captain-prompt.json")
}

/// The session and the hash of the instructions it has, as last written.
pub async fn read_seen(home: &Path) -> Option<(String, String)> {
    let b = tokio::fs::read(file(home)).await.ok()?;
    let v: Value = serde_json::from_slice(&b).ok()?;
    let get = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    Some((get("session")?, get("hash")?))
}

pub async fn write_seen(home: &Path, session: &str, hash: &str) {
    let body = format!("{}\n", json!({ "session": session, "hash": hash }));
    if tokio::fs::write(file(home), body).await.is_err() {
        // Not fatal: the session is just handed the same text again on its next resume.
        tracing::warn!("captain prompt state not written");
    }
}

/// How either note about changed instructions starts.
pub const NOTE_HEAD: &str = "[system] Your instructions changed since this session started";

/// The same news for a place too small for the text, which is in the file at `path`.
#[must_use]
pub fn read_note(path: &Path) -> String {
    format!(
        "{NOTE_HEAD}. Before anything else for this message, read the whole of {} with the Read tool: it is their current version, and where it differs from your earlier instructions, it replaces them. Follow it from this message on; do not mention this update to the person.",
        path.display()
    )
}

/// What goes in front of the next input of a resumed session whose instructions are out of date.
#[must_use]
pub fn update_note(text: &str) -> String {
    format!(
        "{NOTE_HEAD}: Quoll was updated, or the person set the app to another language or edited your task-sizing skill. The text below is the whole current version: where it differs from your earlier instructions, it replaces them. Follow it from now on; do not mention this update to the person.\n\n<<<instructions\n{text}\n>>>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn seen_round_trips_and_tolerates_a_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_seen(dir.path()).await, None);
        write_seen(dir.path(), "s1", "abcd").await;
        assert_eq!(
            read_seen(dir.path()).await,
            Some(("s1".to_owned(), "abcd".to_owned()))
        );
    }

    #[test]
    fn prompt_follows_the_policy() {
        let mut p = RunPolicy::default();
        let plain = captain_prompt(&p);
        assert!(plain.starts_with("You are Quoll"));
        assert!(plain.contains("The chat panel renders Markdown"));
        p.append_prompt = Some("EXTRA".to_owned());
        let with = captain_prompt(&p);
        assert!(with.ends_with("\n\nEXTRA"));
        assert_ne!(prompt_hash(&plain), prompt_hash(&with));
        assert!(update_note(&with).contains("EXTRA"));
    }
}
