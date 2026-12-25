//! The person agreed on a card: the words go out as they stood there. A daemon that stopped before
//! they were out forgot them, while the agent was told that they are posted. The next one looks
//! whether they stand there, and posts them if not (`asks/untold.rs` keeps the answer for it).

use std::time::Duration;

use captain_core::{Ask, AskKind, CreateAskParams};
use serde::Deserialize;

use super::super::Runs;
use super::{LOOK, read};
use crate::clock::{iso_from_ms, ms_from_iso};
use crate::domains::git::cmd::{GhOptions, run_gh};
use crate::domains::subscriptions::answered::close_answered;
use crate::domains::subscriptions::own_words::remember;

/// This computer's clock may be ahead of GitHub's.
const CLOCKS_MS: i64 = 5 * 60 * 1000;
/// A `gh` that outlived a killed daemon is through by then.
const SETTLED_MS: i64 = 10_000;

#[derive(Deserialize)]
struct Comment {
    body: Option<String>,
}

/// Where GitHub's API takes the words for `url`, and where it lists what stands there.
fn endpoints(url: &str) -> Option<(String, String)> {
    let mut parts = url.strip_prefix("https://github.com/")?.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    let (_, place) = (parts.next()?, parts.next()?);
    let repo = format!("repos/{owner}/{name}");
    if let Some((n, id)) = place.split_once("#discussion_r") {
        let all = format!("{repo}/pulls/{n}/comments");
        return Some((format!("{all}/{id}/replies"), all));
    }
    let all = format!("{repo}/issues/{place}/comments");
    Some((all.clone(), all))
}

/// Whether one of the comments in `json` says just `text`.
fn says(json: &str, text: &str) -> Result<bool, serde_json::Error> {
    let plain = |t: &str| t.replace('\r', "").trim().to_owned();
    let all: Vec<Comment> = serde_json::from_str(json)?;
    let mut bodies = all.iter().filter_map(|c| c.body.as_deref());
    Ok(bodies.any(|b| plain(b) == plain(text)))
}

/// Whether `text` stands in the list at `path` since the answer.
async fn stands_there(answered_ms: i64, path: &str, text: &str) -> Result<bool, String> {
    let since = iso_from_ms(answered_ms - CLOCKS_MS);
    let path = format!("{path}?per_page=100&since={since}");
    let opts = GhOptions {
        timeout: Some(LOOK),
        ..GhOptions::default()
    };
    let out = run_gh(&["api", &path], &opts).await;
    if out.code != 0 {
        return Err(out.stderr);
    }
    says(&out.stdout, text).map_err(|e| e.to_string())
}

impl Runs {
    /// `again`: the last daemon stopped while it did this.
    pub async fn post_agreed(&self, ask: &Ask, again: bool) {
        let Some((url, text)) = read(ask) else { return };
        let Some((path, list)) = endpoints(&url) else {
            return;
        };
        if again {
            // An answered card always has its time.
            let now = self.rt.clock.now_ms();
            let answered = ask.answered_at.as_deref().and_then(ms_from_iso);
            let answered = answered.unwrap_or(now);
            let left = (answered + SETTLED_MS - now).clamp(0, SETTLED_MS);
            tokio::time::sleep(Duration::from_millis(left.unsigned_abs())).await;
            match stands_there(answered, &list, &text).await {
                Ok(false) => {}
                Ok(true) => return self.now_stands(&url),
                Err(why) => return self.not_posted(ask, &url, &why),
            }
        }
        remember(&self.rt.config.home, &text, self.rt.clock.now_ms());
        let input = serde_json::json!({ "body": text }).to_string();
        let args = ["api", "-X", "POST", &path, "--input", "-"];
        let opts = GhOptions {
            input: Some(&input),
            ..GhOptions::default()
        };
        let out = run_gh(&args, &opts).await;
        if out.code == 0 {
            tracing::info!(ask = ask.id, url, "posted after the person's yes");
            self.now_stands(&url);
        } else if !self.rt.shutdown.is_cancelled() {
            self.not_posted(ask, &url, &out.stderr);
        }
    }

    fn now_stands(&self, url: &str) {
        let pr = url.split('#').next().unwrap_or(url);
        if let Err(e) = close_answered(&self.store, pr) {
            tracing::warn!(error = %e, "could not close the card about the comment");
        }
    }

    fn not_posted(&self, ask: &Ask, url: &str, why: &str) {
        let why = why.trim();
        tracing::warn!(
            ask = ask.id,
            url,
            why,
            "could not post after the person's yes"
        );
        let p = CreateAskParams {
            body: format!(
                "Quoll could not post your words on GitHub ({url}): {}\n\n{}",
                if why.is_empty() { "no answer" } else { why },
                ask.body.split_once("\n\n").map_or("", |(_, t)| t)
            ),
            task_id: ask.task_id.clone(),
            kind: Some(AskKind::Stuck),
            route_to: Some("user".into()),
            ..CreateAskParams::default()
        };
        if let Err(e) = self
            .store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))
        {
            tracing::error!(error = %e, "could not file an ask");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_words_count_as_posted() {
        let list = r#"[{"body": "Why?"}, {"body": null}, {"body": "It gets a 409.\r\nFixed.\n"}]"#;
        assert!(says(list, "It gets a 409.\nFixed.").unwrap());
        assert!(!says(list, "It gets a 409.").unwrap());
        assert!(says("{}", "x").is_err());
    }

    #[test]
    fn an_answer_and_a_comment_have_their_own_places() {
        let pr = "https://github.com/acme/app/pull/41";
        let all = "repos/acme/app/issues/41/comments".to_owned();
        assert_eq!(endpoints(pr), Some((all.clone(), all)));
        let (post, list) = endpoints(&format!("{pr}#discussion_r77")).unwrap();
        assert_eq!(post, "repos/acme/app/pulls/41/comments/77/replies");
        assert_eq!(list, "repos/acme/app/pulls/41/comments");
    }
}
