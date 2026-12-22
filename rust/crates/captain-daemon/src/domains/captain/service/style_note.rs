//! What the reply style check found, for the person's next message. It was a turn of its own that
//! asked for only "ok": with a message of the person's waiting, Claude read both in one turn,
//! answered "ok", and the question was lost (Mac mini 12/22).

use captain_core::Origin;

use super::Captain;

impl Captain {
    /// Kept for `run_id`'s next message from the person; a newer note replaces it.
    pub(super) fn keep_style_note(&self, run_id: &str, text: &str) {
        self.lock().style_note = Some((run_id.to_owned(), format!("[system] {text}")));
    }

    /// The note this input carries. One about a Captain that is gone is dropped: a new session
    /// did not write that reply.
    pub(super) fn take_style_note(&self, origin: Origin, live: Option<&str>) -> Option<String> {
        if origin != Origin::User {
            return None;
        }
        let (run, note) = self.lock().style_note.take()?;
        (Some(run.as_str()) == live).then_some(note)
    }
}
