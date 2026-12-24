//! What Captain is told beside words the person wrote straight into its session. The app sends them
//! with `run.send`, and the terminal takes keys, so neither passes `deliver`, which puts these notes
//! under a message: after an upgrade Captain went on by its old instructions, and it never heard of
//! the changed task list or of the language the app was set to (a day with real Claude, 12/24).
//! The prompt's hook brings them, not the message: Claude marks typed text of four lines or more as
//! pasted, and pasted words are not all the person's own.

use captain_core::Origin;

use super::Captain;
use super::recall::same_message;
use crate::domains::app_language::language_nudge;
use crate::domains::captain::chat::wire_text;
use crate::domains::captain::prompt_rev::{captain_prompt, fits_beside, read_note, write_seen};

/// The person's newest words that got notes this way, and what of those notes is due again when the
/// person takes the words back.
#[derive(Debug)]
pub(super) struct Beside {
    words: String,
    instructions: bool,
    mentions: Vec<String>,
}

/// What `deliver` put under its newest message.
#[derive(Debug)]
pub(super) struct LastNote {
    pub turn_id: String,
    pub text: String,
    pub mentions: Vec<String>,
}

impl Captain {
    /// The notes for `text`, which the person wrote to run `run_id`; none when `deliver` sent it,
    /// with its notes in it.
    pub(super) async fn beside_words(&self, run_id: &str, text: &str) -> Option<String> {
        let session = self.live().filter(|l| l.id == run_id)?.session_ref?;
        // A command of Claude Code's own.
        if text.trim_start().starts_with('/') {
            return None;
        }
        {
            let mut st = self.lock();
            if let Some(i) = st.delivered.iter().position(|d| same_message(d, text)) {
                st.delivered.drain(..=i);
                return None;
            }
        }
        let mut notes = Vec::new();
        let now = self.policy().await;
        self.track_prompt(&session, &now, true).await;
        let pending = self
            .lock()
            .prompt_pending
            .take_if(|(s, _, _)| *s == session);
        if let Some((_, mark, note)) = &pending
            && fits_beside(note)
        {
            write_seen(&self.opts.home, &session, mark).await;
            notes.push(note.clone());
        } else if let Some((_, mark, _)) = pending {
            // All of the instructions, about 40,000 characters.
            let path = self.opts.home.join("captain").join("instructions.md");
            match tokio::fs::write(&path, captain_prompt(&now)).await {
                Ok(()) => {
                    write_seen(&self.opts.home, &session, &mark).await;
                    notes.push(read_note(&path));
                }
                Err(e) => tracing::warn!(error = %e, "captain instructions not written"),
            }
        }
        let instructions = !notes.is_empty();
        let mentions = self.take_mentions();
        notes.extend(mentions.iter().cloned());
        if let Some(digest) = self.digest_update(Some(&session)) {
            self.digest_given(Some(&digest), Some(&session));
            notes.push(digest.1);
        }
        notes.extend(self.take_style_note(Origin::User, Some(run_id)));
        notes.extend(language_nudge(text, self.reply_language()).map(str::to_owned));
        if notes.is_empty() {
            return None;
        }
        self.lock().beside = Some(Beside {
            words: text.to_owned(),
            instructions,
            mentions,
        });
        Some(notes.join("\n\n"))
    }

    /// `deliver` sent these words of the person's with their notes in them.
    pub(super) fn sent_whole(&self, wire: &str) {
        let mut st = self.lock();
        // A prompt without a hook (taken back, a run that died) must not pile up here.
        let old = st.delivered.len().saturating_sub(7);
        st.delivered.drain(..old);
        st.delivered.push(wire.to_owned());
    }

    /// News that needs no answer. It goes along with Captain's next message, from anybody; with
    /// Captain off there is nobody to tell, as with `notify`.
    pub(super) fn mention(&self, origin: Origin, text: &str) {
        if self.live().is_some() {
            self.lock().mentions.push(wire_text(origin, text));
        }
    }

    pub(super) fn take_mentions(&self) -> Vec<String> {
        std::mem::take(&mut self.lock().mentions)
    }

    pub(super) fn noted(&self, turn_id: &str, text: String, mentions: Vec<String>) {
        self.lock().last_note = (!text.is_empty()).then(|| LastNote {
            turn_id: turn_id.to_owned(),
            text,
            mentions,
        });
    }

    pub(super) fn last_noted(&self) -> Option<String> {
        self.lock().last_note.as_ref().map(|n| n.turn_id.clone())
    }

    /// The message they went along with did not reach Captain: they wait for the next one.
    pub(super) fn mention_again(&self, mut mentions: Vec<String>) {
        let mut st = self.lock();
        mentions.append(&mut st.mentions);
        st.mentions = mentions;
    }

    /// The person took `text` back before Captain read it: the notes beside it are due again.
    pub(super) async fn beside_taken_back(&self, text: &str, session: Option<&str>) {
        let taken = {
            let mut st = self.lock();
            let taken = st.beside.take_if(|b| same_message(&b.words, text));
            if taken.is_some() {
                // Not empty, which would read the last one back from its file.
                "taken back".clone_into(&mut st.digest_seen);
            }
            taken
        };
        let Some(taken) = taken else {
            return;
        };
        self.mention_again(taken.mentions);
        if taken.instructions
            && let Some(session) = session
        {
            write_seen(&self.opts.home, session, "taken back").await;
        }
    }
}
