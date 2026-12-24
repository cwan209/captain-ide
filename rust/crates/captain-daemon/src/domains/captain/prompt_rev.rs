//! A resumed Claude session keeps the system prompt it started with: `--append-system-prompt` on
//! `--resume` is ignored (Mac mini 12/21, Claude 2.1.353, checked with a secret word only the
//! prompt held). So when Captain's instructions change (an upgrade, a reply-language switch), a
//! resumed session would follow the old ones until a checkpoint rotates it. Instead it is handed
//! the current text once, with its next input. The same goes for an edit to the task-sizing
//! skill, which the instructions carry. `captain-prompt.json` remembers which session has which
//! text, across daemon restarts.

use std::path::{Path, PathBuf};

use captain_adapters::role_prompt::{TaskLanguage, captain_language, role_prompt};
use captain_adapters::{AgentRole, ReplyLanguage, RunPolicy};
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

/// Which instructions these are: a hash of all but the language chosen in the app, then that.
#[must_use]
pub fn prompt_mark(p: &RunPolicy) -> String {
    let mut in_english = p.clone();
    in_english.reply_language = p.reply_language.map(|_| ReplyLanguage::En);
    let hash = hex_prefix(&Sha256::digest(captain_prompt(&in_english).as_bytes()), 8);
    match p.reply_language {
        None => hash,
        Some(ReplyLanguage::En) => format!("{hash}-en"),
        Some(ReplyLanguage::Zh) => format!("{hash}-zh"),
    }
}

/// The note for a session that has the instructions marked `seen`. After a switch of the app's
/// language it holds only that: each one cost a reading of all 40,000 characters (12/24).
#[must_use]
pub fn changed_note(p: &RunPolicy, seen: Option<&str>) -> String {
    let mark = prompt_mark(p);
    if let (Some(language), Some((had, _)), Some((hash, _))) = (
        p.reply_language,
        seen.and_then(|s| s.split_once('-')),
        mark.split_once('-'),
    ) && had == hash
    {
        return format!(
            "{NOTE_HEAD}: the person set the app to another language, nothing else is new. This replaces what they say about it; do not mention it to the person. {}",
            captain_language(language)
        );
    }
    update_note(&captain_prompt(p))
}

/// Whether a note is small enough to stand beside a prompt: Claude cuts one at 10,000 characters.
#[must_use]
pub fn fits_beside(note: &str) -> bool {
    note.chars().count() < 4_000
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
        let extra = prompt_mark(&p);
        assert_ne!(prompt_mark(&RunPolicy::default()), extra);
        assert!(update_note(&with).contains("EXTRA"));
    }

    #[test]
    fn a_switch_of_language_brings_only_that() {
        let mut p = RunPolicy {
            append_prompt: Some("EXTRA".to_owned()),
            reply_language: Some(ReplyLanguage::En),
            ..RunPolicy::default()
        };
        let english = prompt_mark(&p);
        p.reply_language = Some(ReplyLanguage::Zh);
        assert_ne!(prompt_mark(&p), english);
        let note = changed_note(&p, Some(&english));
        assert!(note.contains("用中文回复") && !note.contains("EXTRA"));
        assert!(fits_beside(&note));
        // Anything else that changed brings all of it.
        for seen in [None, Some("older"), Some("older-en")] {
            assert!(changed_note(&p, seen).contains("EXTRA"));
        }
        p.append_prompt = Some("OTHER".to_owned());
        assert!(changed_note(&p, Some(&english)).contains("OTHER"));
    }
}
