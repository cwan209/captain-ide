//! What an agent writes on GitHub stands there under the person's own name and cannot be taken back.
//! A worker answered a reviewer because its leader said so; nobody had asked the person (real
//! Claude, 12/25). So such a command runs only when the person asked for it, or on a PR of the task
//! itself that nobody else has written on. Else it does not run: the person gets one card with the
//! words, the agent goes on, and on a yes the daemon posts them.

mod asked;

use std::time::Duration;

use captain_adapters::{Post, Posting, ReplyLanguage};
use captain_core::domains::wiki::ArtifactListParams;
use captain_core::{Ask, AskKind, AskListParams, AskState, Core, CreateAskParams, Run, RunRole};
use captain_protocol::CaptainError;
use serde::Deserialize;
use serde_json::Value;

use super::Runs;
use crate::domains::app_language::{answer_in, app_language};
use crate::domains::git::cmd::{GhOptions, run_gh};
use crate::domains::subscriptions::answered::close_answered;
use crate::domains::subscriptions::pr_links::prs_in;
use crate::domains::trials::start::is_yes;

/// The agent's command waits for this look.
const LOOK: Duration = Duration::from_secs(15);

const UNCLEAR: &str = "Refused: what stands on GitHub stands there under the person's own name, so they see it first, and this command does not show Quoll all of it. If the person should say this, write it as one plain command with nothing else in it: `gh pr comment <the PR's full URL> --body '<text>'`, or for the answer to a comment on the code `gh api repos/<owner>/<repo>/pulls/<number>/comments/<id>/replies -f body='<text>'`. They then get it as a card. Never approve or refuse a PR for them. Otherwise put it in your evidence.";
const A_CHECK: &str =
    "Refused: a check writes nothing on GitHub. What you found goes in your verdict.";
const ASKED: &str = "Not posted, and that is fine: what stands on GitHub stands there under the person's own name. They now have a card with these words, and Quoll posts them when they agree. Do not wait, do not post it another way, and do not ask about it: go on with your task, and do not call it blocked for this. In your evidence say that the answer waits for them.";
const WAITS: &str = "Not posted: the person already has a card with words of yours for this place and has not answered yet. Do not post it another way; go on with your task.";
const QUOLL_ASKS: &str = "Not posted: Quoll is asking the person right now about words for this PR, and posts those when they agree. Do not post it another way; go on with your task, and put what else there is to say in your evidence.";
const NO: &str =
    "Not posted: the person was asked about these words and did not agree. Leave it, and go on.";
const POSTED: &str = "Quoll has posted these words already, after the person agreed. Go on.";

/// How the card starts, asks for a new comment or an answer, and what it offers.
struct Words {
    lead: &'static str,
    comment: &'static str,
    answer: &'static str,
    yes: &'static str,
    no: &'static str,
}
const EN: Words = Words {
    lead: "Post this on GitHub in your name, on ",
    comment: "?",
    answer: " as the answer to a comment?",
    yes: "Post it",
    no: "Don't post it",
};
const ZH: Words = Words {
    lead: "用你的名字在 GitHub 上发表这段话？位置：",
    comment: "",
    answer: " 里的一条评论，作为回复",
    yes: "发",
    no: "不发",
};

fn body(w: &Words, url: &str, post: &Post) -> String {
    let kind = if post.answers.is_some() {
        w.answer
    } else {
        w.comment
    };
    let quote: Vec<String> = post.text.lines().map(|l| format!("> {l}")).collect();
    format!(
        "{}[#{}]({url}){kind}\n\n{}",
        w.lead,
        post.number,
        quote.join("\n")
    )
}

/// The address and the words of one of these cards.
fn read(ask: &Ask) -> Option<(String, String)> {
    let ours = ask.author == "system"
        && ask.kind == AskKind::Question
        && [EN, ZH].iter().any(|w| ask.body.starts_with(w.lead));
    let (first, text) = ask.body.split_once("\n\n").filter(|_| ours)?;
    let url = first.split_once("](")?.1.split_once(')')?.0;
    let text: Vec<&str> = text
        .lines()
        .map(|l| l.strip_prefix("> ").unwrap_or_default())
        .collect();
    Some((url.to_owned(), text.join("\n")))
}

/// Whether `ask` is a card about words to post: only the person answers it.
#[must_use]
pub fn is_to_post(ask: &Ask) -> bool {
    read(ask).is_some()
}

/// Whether its answer is the yes, by its button or typed: the daemon acts on that itself.
#[must_use]
pub fn is_agreed(ask: &Ask) -> bool {
    is_to_post(ask) && ask.answer.as_deref().is_some_and(is_yes)
}

/// Whether `ask` is a card of the chat agent with words for the PR at `place`: the person said "tell
/// Ana", and both it and the leader wrote to Ana (real Claude, 12/25).
fn quoll_asks(ask: &Ask, place: &str, number: u64) -> bool {
    let body = &ask.body;
    let named = body.match_indices(place).any(|(at, _)| {
        let after = body.get(at + place.len()..).unwrap_or_default();
        !after.starts_with(|c: char| c.is_ascii_digit())
    });
    ask.state == AskState::Open
        && ask.author == "captain"
        && named
        && (body.lines().any(|l| l.trim_start().starts_with('>'))
            || asked::asks_to_write(body, number, false))
}

/// Where GitHub's API takes the words for `url`.
fn endpoint(url: &str) -> Option<String> {
    let mut parts = url.strip_prefix("https://github.com/")?.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    let (_, place) = (parts.next()?, parts.next()?);
    Some(match place.split_once("#discussion_r") {
        Some((n, id)) => format!("repos/{owner}/{name}/pulls/{n}/comments/{id}/replies"),
        None => format!("repos/{owner}/{name}/issues/{place}/comments"),
    })
}

#[derive(Deserialize)]
struct Login {
    login: String,
}
#[derive(Deserialize)]
struct By {
    author: Option<Login>,
}
#[derive(Deserialize)]
struct Written {
    author: Login,
    comments: Vec<By>,
    reviews: Vec<By>,
}

/// Whether nobody but who opened it, and bots, wrote on the PR, by `gh pr view`'s answer.
fn only_ours(json: &str) -> bool {
    serde_json::from_str::<Written>(json).is_ok_and(|w| {
        let ours = |b: &By| {
            b.author
                .as_ref()
                .is_some_and(|a| a.login == w.author.login || a.login.ends_with("[bot]"))
        };
        w.comments.iter().chain(&w.reviews).all(ours)
    })
}

/// The PRs of the tree that `task` is in.
fn prs_of_tree(c: &Core, task: &str) -> Result<Vec<(String, String)>, CaptainError> {
    let mut root = c.task_row(task)?;
    while let Some(up) = root.parent_id.clone() {
        root = c.task_row(&up)?;
    }
    let all = c.artifact_list(&ArtifactListParams {
        root_id: Some(root.id),
        kind: Some("pr".into()),
        ..ArtifactListParams::default()
    })?;
    Ok(all.iter().flat_map(|a| prs_in(&a.ref_)).collect())
}

impl Runs {
    /// The hook's reply that keeps an agent's words off GitHub; `None` lets the command go on.
    pub async fn hold_post(&self, run_id: &str, event: &str, payload: &Value) -> Option<String> {
        let run = self.get(run_id).ok()?;
        let adapter = self.adapter(&run.adapter).ok()?;
        let posting = adapter.posting(event, payload)?;
        let why = match posting {
            _ if run.role == RunRole::Verifier => Some(A_CHECK),
            Posting::Unclear => Some(UNCLEAR),
            Posting::One(post) => self.why_not(&run, post).await.unwrap_or_else(|e| {
                tracing::warn!(run_id, error = %e, "could not check what an agent posts");
                Some(UNCLEAR)
            }),
        }?;
        tracing::info!(run_id, why, "an agent's words did not go to GitHub");
        adapter.refusal_reply(why)
    }

    async fn why_not(&self, run: &Run, post: Post) -> Result<Option<&'static str>, CaptainError> {
        let Some(task) = run.task_id.as_deref() else {
            return Ok(Some(UNCLEAR));
        };
        let (prs, said) = self
            .store
            .query(|c| Ok((prs_of_tree(c, task)?, c.persons_words(task)?)))?;
        let tail = format!("#{}", post.number);
        let named = post.repo.as_ref().map(|r| format!("{r}{tail}"));
        let own = prs.iter().find(|(key, _)| match &named {
            Some(n) => key.eq_ignore_ascii_case(n),
            None => !post.issue && key.ends_with(&tail),
        });
        let place = match (own, &post.repo) {
            (Some((_, url)), _) => url.clone(),
            (None, Some(repo)) => {
                let kind = if post.issue { "issues" } else { "pull" };
                format!("https://github.com/{repo}/{kind}/{}", post.number)
            }
            (None, None) => return Ok(Some(UNCLEAR)),
        };
        let only = own.is_some_and(|(key, _)| prs.iter().all(|(k, _)| k == key));
        if said
            .iter()
            .any(|s| asked::asks_to_write(s, post.number, only))
        {
            return Ok(None);
        }
        let url = match post.answers {
            Some(id) => format!("{place}#discussion_r{id}"),
            None => place.clone(),
        };
        if let Some(why) = self.asked_before(task, &url, &post.text)? {
            return Ok(Some(why));
        }
        let all = self.store.query(|c| c.ask_all(&AskListParams::default()))?;
        if all.iter().any(|a| quoll_asks(a, &place, post.number)) {
            return Ok(Some(QUOLL_ASKS));
        }
        // An answer is one to somebody.
        if own.is_some() && post.answers.is_none() && Self::is_only_ours(&place).await {
            return Ok(None);
        }
        let w = match answer_in(&said.join("\n"), app_language(&self.opts.home)) {
            ReplyLanguage::Zh => ZH,
            ReplyLanguage::En => EN,
        };
        let p = CreateAskParams {
            body: body(&w, &url, &post),
            task_id: Some(task.to_owned()),
            run_id: Some(run.id.clone()),
            kind: Some(AskKind::Question),
            route_to: Some("user".into()),
            options: vec![w.yes.into(), w.no.into()],
            // The agent does not wait: the card stays when its task is done.
            goes_on_with: Some(w.no.into()),
            ..CreateAskParams::default()
        };
        self.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
        Ok(Some(ASKED))
    }

    /// What became of an earlier card of this task for the same place.
    fn asked_before(
        &self,
        task: &str,
        url: &str,
        text: &str,
    ) -> Result<Option<&'static str>, CaptainError> {
        let all = self.store.query(|c| c.ask_all(&AskListParams::default()))?;
        let of_place = all.iter().filter(|a| a.task_id.as_deref() == Some(task));
        for a in of_place {
            let Some((_, said)) = read(a).filter(|(at, _)| at == url) else {
                continue;
            };
            if a.state == AskState::Open {
                return Ok(Some(WAITS));
            }
            if said.trim() == text.trim() {
                return Ok(Some(if is_agreed(a) { POSTED } else { NO }));
            }
        }
        Ok(None)
    }

    async fn is_only_ours(url: &str) -> bool {
        let opts = GhOptions {
            timeout: Some(LOOK),
            ..GhOptions::default()
        };
        let args = ["pr", "view", url, "--json", "author,comments,reviews"];
        let out = run_gh(&args, &opts).await;
        out.code == 0 && only_ours(&out.stdout)
    }

    /// The person agreed on a card: the words go out as they stood there.
    pub async fn post_agreed(&self, ask: &Ask) {
        let Some((url, text)) = read(ask) else { return };
        let Some(path) = endpoint(&url) else { return };
        let input = serde_json::json!({ "body": text }).to_string();
        let args = ["api", "-X", "POST", &path, "--input", "-"];
        let opts = GhOptions {
            input: Some(&input),
            ..GhOptions::default()
        };
        let out = run_gh(&args, &opts).await;
        if out.code == 0 {
            tracing::info!(ask = ask.id, url, "posted after the person's yes");
            let pr = url.split('#').next().unwrap_or(&url);
            if let Err(e) = close_answered(&self.store, pr) {
                tracing::warn!(error = %e, "could not close the card about the comment");
            }
            return;
        }
        let why = out.stderr.trim();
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
    use serde_json::json;

    use super::*;

    #[test]
    fn a_card_of_the_chat_agent_holds_other_words_for_the_same_pr() {
        let place = "https://github.com/acme/app/pull/3";
        let card = |author: &str, body: &str| -> Ask {
            serde_json::from_value(json!({
                "id": "a_1", "seq": 1, "author": author, "kind": "question", "body": body,
                "state": "open", "routeTo": "user", "createdAt": "2026-12-25T00:00:00.000Z",
            }))
            .unwrap()
        };
        let quoted = format!("Post this on {place}?\n\n> Done, thanks!");
        let named = format!(
            "要在 acme/app#3（{place}）上用下面这段话回复 Ana 吗？\n\n拟发的评论：\n\"Yes, added.\""
        );
        for body in [&quoted, &named] {
            assert!(quoll_asks(&card("captain", body), place, 3), "{body}");
            assert!(!quoll_asks(&card("run:r_1", body), place, 3), "{body}");
        }
        let other = quoted.replace("pull/3", "pull/31");
        assert!(!quoll_asks(&card("captain", &other), place, 3));
        let merge = format!("Merge {place}?");
        assert!(!quoll_asks(&card("captain", &merge), place, 3));
    }
}
