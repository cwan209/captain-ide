//! Which of Captain's closing replies say nothing to the person. Captain answers workers' and the
//! daemon's messages too, and is told to end those turns with only "ok". It does not always: Luke
//! got "Nothing new; waiting on the person." and "ok" under a real answer (12/22). Left out only
//! when the message it answers cannot hold news for the person; in doubt a reply shows.

use std::collections::{HashMap, HashSet};

use super::chat::Item;
use super::marks::{THUMB, bare, given};

/// How the daemon's own upkeep messages to Captain begin (`Captain::nudge_check`,
/// `Captain::rotate`, and up to v0.3.0, so in older histories, the reply style check). Nothing in
/// the answer is for the person: "Nothing new; waiting on the person." was a fresh session's
/// answer to the second one (real Claude, 12/22).
const HOUSEKEEPING: [&str; 3] = [
    "Checkpoint time",
    "Continue from the checkpoint above",
    "Reply style check on your last reply",
];

/// What Captain was told in each turn that is not the person's.
#[derive(Default)]
pub struct Quiet {
    /// Turn → who wrote the message (`agent` or `system`) and what it says.
    asked: HashMap<String, (String, String)>,
    /// Turns in which Captain told the person something with `capi captain say`: the closing
    /// reply there repeats it (Luke 12/22: "repeated").
    said: HashSet<String>,
    /// Turns during which the person wrote: Captain may answer them in that turn's reply.
    person_wrote: HashSet<String>,
    /// Turns of the person's thumbs-ups: a bare "ok" back says nothing.
    thumbed: HashSet<String>,
}

impl Quiet {
    #[must_use]
    pub fn read(items: &[Item]) -> Self {
        let mut q = Self::default();
        let mut person_at = None;
        let mut asked_at: HashMap<&str, usize> = HashMap::new();
        for (at, i) in items.iter().enumerate() {
            match (i.origin.as_str(), i.kind.as_str()) {
                ("captain_say", _) => {
                    q.said.insert(i.turn_id.clone());
                }
                ("user", "user_text") => {
                    person_at = Some(at);
                    if bare(&i.body) == Some(THUMB)
                        || given(&i.body).is_some_and(|(_, m)| m == THUMB)
                    {
                        q.thumbed.insert(i.turn_id.clone());
                    }
                }
                (_, "user_text") => {
                    asked_at.insert(&i.turn_id, at);
                    q.asked
                        .insert(i.turn_id.clone(), (i.origin.clone(), i.body.clone()));
                }
                (_, "assistant_text") => {
                    if let (Some(asked), Some(person)) =
                        (asked_at.get(i.turn_id.as_str()), person_at)
                        && person > *asked
                    {
                        q.person_wrote.insert(i.turn_id.clone());
                    }
                }
                _ => {}
            }
        }
        q
    }

    /// What of this reply the person reads; `None` when nothing in it is for them.
    #[must_use]
    pub fn shown<'a>(&self, i: &'a Item) -> Option<&'a str> {
        let body = i.body.trim();
        if !matches!(i.origin.as_str(), "agent" | "system") {
            let nothing =
                self.thumbed.contains(&i.turn_id) && (is_bare_ok(body) || bare(body).is_some());
            return (!nothing).then_some(body);
        }
        // Given while the person's own message waited, it is for that one.
        if bare(body).is_some() {
            return self.person_wrote.contains(&i.turn_id).then_some(body);
        }
        // Its prompt has Captain end a turn it need not act on with "ok" (Mac mini 12/21).
        let (words, signed_off) = match body.rsplit_once('\n') {
            _ if is_bare_ok(body) => return None,
            Some((words, last)) if is_bare_ok(last) => (words.trim_end(), true),
            _ => (body, false),
        };
        if self.person_wrote.contains(&i.turn_id) {
            return Some(words);
        }
        if self.said.contains(&i.turn_id) {
            return None;
        }
        let nothing_new =
            self.asked
                .get(&i.turn_id)
                .is_some_and(|(origin, text)| match origin.as_str() {
                    "system" => HOUSEKEEPING.iter().any(|h| text.starts_with(h)),
                    _ => signed_off && !is_outcome(text),
                });
        (!nothing_new).then_some(words)
    }
}

/// A task that is done or blocked, a finished eval or a worker's question: the person may be
/// waiting for it, so words in front of an "ok" stay when Captain forgot `capi captain say`.
fn is_outcome(text: &str) -> bool {
    [" is now done ", " is now blocked ", " is done: "]
        .iter()
        .any(|w| text.contains(w))
        || text.starts_with("Question ")
}

/// Words that only close a turn. In a Chinese chat Captain wrote "好的。" for the "ok" it is asked
/// for, three times in two tasks (real Claude, 12/22).
pub(super) fn is_bare_ok(body: &str) -> bool {
    let t = body.trim().trim_end_matches(['.', '。', '!', '！']);
    let zh = ["好", "好的", "收到", "知道了", "明白"]; // lang: as-is
    zh.contains(&t)
        || ["ok", "okay", "noted"]
            .iter()
            .any(|w| t.eq_ignore_ascii_case(w))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::views::captain::chat::lines;

    const NOISE: &str = "Nothing new; waiting on the person.\n\nok";

    fn row(turn: &str, origin: &str, kind: &str, body: &str) -> Value {
        json!({"turnId": turn, "origin": origin, "kind": kind, "body": body})
    }

    /// What shows of `reply` to `message`.
    fn reply_to(origin: &str, message: &str, reply: &str) -> Vec<String> {
        read(&[
            row("t1", origin, "user_text", message),
            row("t1", origin, "assistant_text", reply),
        ])
    }

    fn read(items: &[Value]) -> Vec<String> {
        lines(&json!({ "items": items }))
            .into_iter()
            .map(|l| l.text)
            .collect()
    }

    #[test]
    fn an_answer_to_housekeeping_never_shows() {
        let style = "Reply style check on your last reply to the person:\n- Write in Chinese.";
        let checkpoint = "Checkpoint time (it has been a while). Run `capi captain checkpoint`.";
        let fresh = "Continue from the checkpoint above. Nothing new has arrived yet.";
        for message in [style, checkpoint, fresh] {
            assert!(reply_to("system", message, NOISE).is_empty());
            assert!(reply_to("system", message, "Checkpoint saved.").is_empty());
        }
    }

    #[test]
    fn routine_news_signed_off_with_ok_stays_out() {
        let created = "Task t_1 \"x\" was created by the person, by hand. No reply needed.";
        for noise in [NOISE, "ok", "Noted.", "好的。", "没有新消息。\n\n好的。"] {
            assert!(reply_to("agent", created, noise).is_empty(), "{noise}");
        }
        // No sign-off: Captain may mean it for the person.
        let kept = "Two tasks now do the same work.";
        assert_eq!(reply_to("agent", created, kept), [kept]);
    }

    #[test]
    fn what_the_person_may_wait_for_shows_without_the_ok() {
        for (origin, news) in [
            ("agent", "Task t_1 \"x\" is now done (by run r_1)."),
            (
                "agent",
                "Task t_1 \"x\" is now blocked (by run r_1): it is not done.",
            ),
            (
                "agent",
                "Eval tr_1 on task t_1 \"x\" is done: compare with `capi eval show tr_1`.",
            ),
            (
                "agent",
                "Question a_1 from run r_1 on task t_1: which port?",
            ),
            ("system", "[plan sent back] t_1: split the API part"),
        ] {
            assert_eq!(
                reply_to(origin, news, "40 GB are free.\n\nok"),
                ["40 GB are free."]
            );
        }
        // The message is on an older page: in doubt it shows.
        let lone = [row("t1", "agent", "assistant_text", "40 GB are free.\nok")];
        assert_eq!(read(&lone), ["40 GB are free."]);
    }

    #[test]
    fn a_reply_that_may_answer_the_person_shows() {
        let checkpoint = "Checkpoint time (it has been a while).";
        let got = read(&[
            row("t1", "system", "user_text", checkpoint),
            row("t2", "user", "user_text", "which port?"),
            row("t1", "captain_say", "assistant_text", "Saved."),
            row("t1", "system", "assistant_text", "Port 8080.\n\nok"),
        ]);
        assert_eq!(got, ["which port?", "Saved.", "Port 8080."]);
        // Written after that turn ended: no answer to it.
        let got = read(&[
            row("t1", "system", "user_text", checkpoint),
            row("t1", "system", "assistant_text", NOISE),
            row("t2", "user", "user_text", "which port?"),
        ]);
        assert_eq!(got, ["which port?"]);
        assert_eq!(read(&[row("t3", "user", "assistant_text", "ok")]), ["ok"]);
    }

    #[test]
    fn a_thumb_back_shows_only_on_the_persons_own_words() {
        let news = "Task t_1 \"x\" is now done (by run r_1).";
        assert!(reply_to("agent", news, "👍").is_empty());
        assert!(reply_to("agent", news, "👀").is_empty());
        assert_eq!(reply_to("user", "以后都用中文", "👍").len(), 2);
        // A 👎 or ❓ asks for words: whatever comes back shows.
        for asks in ["> Captain: 开始吗？\n\n👎", "> Captain: 开始吗？\n\n❓"] {
            assert_eq!(reply_to("user", asks, "好的。").len(), 2);
        }
        let theirs = "> Captain: 开始吗？\n\n👍";
        for nothing in ["👍", "👀", "ok", "好的。"] {
            assert_eq!(reply_to("user", theirs, nothing), [theirs], "{nothing}");
        }
        assert_eq!(reply_to("user", theirs, "开始了。"), [theirs, "开始了。"]);
    }
}
