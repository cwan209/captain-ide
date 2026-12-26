//! `captain.pr` (1.63): one thing the person asked for in so many words on one PR, done by the
//! daemon with their `gh` login. No task, no worker, no verifier (Luke 12/24: "Surely you don't
//! need opus to just approve a pr"). It rests on their own message or on their answer to a card
//! that names the PR ([`refusal`]), once per message, and leaves a line in the chat.

use std::collections::{BTreeMap, BTreeSet};

use captain_adapters::ReplyLanguage;
use captain_core::domains::wiki::ArtifactListParams;
use captain_core::{
    Ask, AskListParams, AskState, CaptainHistoryParams, CaptainMessage, CaptainMessageKind, Origin,
    Run, RunRole,
};
use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;
use serde_json::{Value, json};

use super::Captain;
use super::pr_after::{after_checks, as_corrected, waits_for_checks};
use super::pr_agreed::agreed;
use super::pr_begun::went_through;
use super::pr_grew::grew;
use super::pr_stacked::pointed_at_main;
use super::pr_when_done::Standing;
use super::recall::is_recalled;
use crate::clock::ms_from_iso;
use crate::domains::app_language::answer_in;
use crate::domains::captain::pr_words::{
    Action, Said, card_refusal, holds_up, is_named, is_of_others, is_pr, is_the_yes,
    promises_to_solve, refusal, says_to_solve, speaks_of_merging, takes_back, undoes,
};
use crate::domains::git::cmd::{GhOptions, run_gh};
use crate::domains::git::ship::is_offline;
use crate::domains::git::ship::pr_buttons::{How, failed, repo_of};
use crate::domains::git::ship::push_to_pr::went_by_us;
use crate::domains::proc::Output;
use crate::domains::sources::pace::PrMoved;
use crate::domains::sources::pr_checks::{is_over, sees_only};
use crate::domains::subscriptions::answered::close_answered;
use crate::domains::subscriptions::own_words::remember;
use crate::run_control::short_id;

/// Starts the history row that says an order was carried out: `pr order <action> <url> <source>`.
pub(super) const DONE: &str = "pr order ";
/// An older order may have been overtaken by what happened since.
pub(super) const FRESH_MS: i64 = 2 * 60 * 60 * 1000;
/// How many of the person's newest messages can hold the order.
const NEWEST: usize = 5;

#[derive(Debug, Deserialize)]
pub struct PrOrder {
    pub url: String,
    pub action: Action,
    /// The person's words, as they wrote them.
    pub words: String,
    /// The comment or the label.
    pub text: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Seen {
    state: String,
    title: String,
    is_draft: bool,
    pub(super) head_ref_oid: String,
    pub(super) base_ref_name: String,
    #[serde(default)]
    pub(super) head_ref_name: String,
    /// Of the repository it comes from, a fork maybe. None once that is deleted.
    #[serde(default)]
    pub(super) head_repository: Option<Named>,
    #[serde(default)]
    pub(super) head_repository_owner: Option<Login>,
}

#[derive(Debug, Deserialize)]
pub(super) struct Named {
    pub(super) name: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct Login {
    pub(super) login: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repo {
    default_branch_ref: Branch,
}

#[derive(Debug, Deserialize)]
struct Branch {
    name: String,
}

pub(super) fn invalid(msg: &str) -> CaptainError {
    CaptainError::new(ErrorCode::Validation, msg)
}

pub(super) fn conflict(msg: String) -> CaptainError {
    CaptainError::new(ErrorCode::Conflict, msg)
}

/// What an order rests on.
pub(super) struct Given {
    /// The message or the card.
    pub source: String,
    pub at: i64,
    /// Whether it says to solve conflicts first.
    pub solves: bool,
    /// Their words, when they ask for it once the checks have passed.
    pub condition: Option<String>,
}

/// `text` with runs of white space as one space: a shell argument loses the line breaks.
pub(super) fn squeezed(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn spoken(m: &CaptainMessage, items: &[CaptainMessage]) -> bool {
    m.origin == Origin::User && m.kind == CaptainMessageKind::UserText && !is_recalled(items, &m.id)
}

fn is_choice(card: &Ask, answer: &str) -> bool {
    card.options.iter().any(|o| o.trim() == answer.trim())
}

/// How the row of an answer to the card with the id `card` begins in the chat.
pub(super) fn row_of(card: &str) -> String {
    format!("Answer to your question {}:", short_id(card))
}

/// What the person has read or written before the row `end`.
fn told(items: &[CaptainMessage], end: usize) -> Vec<&str> {
    let texts = |m: &&CaptainMessage| {
        matches!(
            m.kind,
            CaptainMessageKind::UserText | CaptainMessageKind::AssistantText
        ) && matches!(m.origin, Origin::User | Origin::CaptainSay)
    };
    let before = items.iter().take(end).filter(texts);
    before.map(|m| m.body.as_str()).collect()
}

/// The message or card that orders `p`, or why nothing does. `open`: the open PRs of its
/// repository, empty where GitHub was not asked. `titles`: what else the person may call them.
/// `own`: Quoll's PRs, and whether Quoll has seen PRs of this repository only.
fn order(
    items: &[CaptainMessage],
    cards: &[Ask],
    p: &PrOrder,
    now_ms: i64,
    (open, titles): (&BTreeMap<String, String>, &BTreeMap<String, String>),
    (own, alone): (&BTreeSet<String>, bool),
) -> Result<String, String> {
    let words = squeezed(&p.words);
    let fresh = |at: &str| ms_from_iso(at).is_some_and(|t| now_ms - t <= FRESH_MS);
    let text = p.text.as_deref();
    // Of the newest words that have it: an older card with the same choice gave its reason for a click
    // that something else held up, and Quoll asked about that (real Claude, 12/26).
    let mut why = ("", "the person did not say this lately".to_owned());
    let said: Vec<(usize, &CaptainMessage)> = items
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, m)| spoken(m, items))
        .take(NEWEST)
        .collect();
    // The person's click on a card also stands in the chat, a moment later and with the question
    // around it, which is no plain order: the card is judged below, by the answer alone. One about
    // other PRs says nothing of this one, unless they typed more than a choice: "Merge" for #1 held
    // up the rest (real Claude, 12/25).
    let of_card = |m: &CaptainMessage| {
        cards.iter().any(|a| {
            let answer = a.answer.as_deref().unwrap_or_default();
            let of_others = || {
                is_of_others(&a.body, &p.url)
                    && (is_choice(a, answer) || !takes_back(answer, p.action))
            };
            // A card that asks about no PR at all neither: "add a table of contents?" answered right
            // after a click on "Merge" undid that click (real Claude, 12/25).
            let of_none = || {
                ![a.body.as_str(), answer]
                    .iter()
                    .any(|t| speaks_of_merging(t) || t.contains("/pull/"))
                    && !holds_up(answer)
            };
            m.body.starts_with(&row_of(&a.id))
                && (is_named(&a.body, &p.url) || of_others() || of_none())
        })
    };
    let held_since = |at: &str| {
        // Every later message, not only the newest: a "wait" does not wear off.
        let message = items
            .iter()
            .filter(|m| spoken(m, items) && m.created_at.as_str() > at && !of_card(m))
            .any(|m| undoes(&m.body, p.action, &p.url));
        let card = cards.iter().any(|a| {
            let later = a.answered_at.as_deref().is_some_and(|t| t > at);
            let answer = a.answer.as_deref().unwrap_or_default();
            later && is_named(&a.body, &p.url) && takes_back(answer, p.action)
        });
        message || card
    };
    let used = |id: &str| {
        let row = format!("{DONE}{} {} {id}", p.action.name(), p.url);
        items
            .iter()
            .any(|m| m.kind == CaptainMessageKind::Event && m.body == row)
    };
    let allowed = |id: &str, at: &str, no: Option<String>| {
        no.or_else(|| {
            held_since(at).then(|| "the person said something against it afterwards".to_owned())
        })
        .or_else(|| used(id).then(|| "this was already done for these words".to_owned()))
    };
    for (i, m) in &said {
        if words.is_empty() || !squeezed(&m.body).contains(&words) || !fresh(&m.created_at) {
            continue;
        }
        // The row of a click has the question in it too: its reason hid the one of the card.
        if cards.iter().any(|a| m.body.starts_with(&row_of(&a.id))) {
            continue;
        }
        let said = Said {
            words: &m.body,
            before: told(items, *i),
            mine: items
                .iter()
                .take(*i)
                .filter(|m| spoken(m, items))
                .map(|m| m.body.as_str())
                .collect(),
            answers: answers(items, *i),
            open: with_done(items, &open.keys().cloned().collect(), &m.id),
            own: own.clone(),
            alone,
            titles: titles.clone(),
        };
        match allowed(&m.id, &m.created_at, refusal(&said, p.action, &p.url, text)) {
            None => return Ok(m.id.clone()),
            Some(no) if m.created_at.as_str() > why.0 => why = (&m.created_at, no),
            Some(_) => {}
        }
    }
    for a in cards {
        let (Some(answer), Some(at)) = (&a.answer, &a.answered_at) else {
            continue;
        };
        let theirs = a.closed_by.as_deref() == Some("user") && fresh(at);
        if !theirs || !squeezed(answer).contains(&words) {
            continue;
        }
        let clicked = p.action == Action::Comment
            && text.is_some_and(|t| is_the_yes(&a.body, &a.options, answer, &p.url, t));
        let no = card_refusal(&a.body, answer, p.action, &p.url, text).filter(|_| !clicked);
        match allowed(&a.id, at, no) {
            None => return Ok(a.id.clone()),
            Some(no) if at.as_str() > why.0 => why = (at, no),
            Some(_) => {}
        }
    }
    Err(why.1)
}

/// What Quoll wrote before the row `end`, each with how many of the person's messages came before it.
/// Its answer to them has the origin of a notice when one turn answered both (real Claude, 12/25).
fn answers(items: &[CaptainMessage], end: usize) -> Vec<(usize, &str)> {
    let mut mine = 0;
    let mut found = Vec::new();
    for m in items.iter().take(end) {
        if spoken(m, items) {
            mine += 1;
        } else if m.kind == CaptainMessageKind::AssistantText {
            found.push((mine, m.body.as_str()));
        }
    }
    found
}

/// `open` and the PRs already done for the message `id`: the second of "those three" is still one of
/// three after the first was merged, and the next PR to open is not the one they meant.
fn with_done(items: &[CaptainMessage], open: &BTreeSet<String>, id: &str) -> BTreeSet<String> {
    if open.is_empty() {
        return BTreeSet::new();
    }
    let done = items
        .iter()
        .filter(|m| m.kind == CaptainMessageKind::Event)
        .filter_map(|m| m.body.strip_prefix(DONE)?.strip_suffix(id))
        .filter_map(|row| Some(row.trim().split_once(' ')?.1.to_owned()));
    done.chain(open.iter().cloned()).collect()
}

/// `text` as a Markdown quote.
fn quote(text: &str) -> String {
    let lines = text.lines().map(|l| format!("> {l}"));
    lines.collect::<Vec<_>>().join("\n")
}

/// How Captain asks for `p` on a card whose answer then counts.
pub(super) fn card_hint(p: &PrOrder) -> String {
    let (verb, url) = (p.action.name(), &p.url);
    let (question, more) = match p.action {
        Action::Comment => (format!("Comment on {url}: <the full comment>"), true),
        Action::Label => (format!("Label {url} <the label>?"), true),
        _ => (format!("{verb} {url}?"), false),
    };
    let text = if more { " and the same --text" } else { "" };
    // Without this the chat agent blamed the draft and sent the person to GitHub (12/24).
    let draft = if p.action == Action::Merge {
        ". This is the only reason: that a PR Quoll opened is a draft is none, so never send them to GitHub to mark it ready. When they say it again, run this again"
    } else {
        ""
    };
    // Refused for "Rosa 点头，合吧", it asked only "合并 #1 吗？": one careless tap would have merged
    // what still waited for Rosa (real Claude, 12/26).
    let waits = if more {
        ""
    } else {
        "when their words wait for somebody, a day or a change, ask nothing now: say in one line what you wait for, and do it when they say that it has come. When you do need a card, its first sentence names what is still open (\"Rosa has not agreed yet. Merge #2 all the same?\"). Otherwise "
    };
    // One card for five PRs was refused after the click (real Claude, 12/25).
    let several = if more {
        ""
    } else {
        ". For several PRs one card will do when its first sentence only asks, with how many or the number of each (\"Merge #2 and #3?\"), the full URL of every one follows (you may say a few words about each there), and a choice only says what to do (\"Merge both\", \"Merge #2 and #3\", \"Merge #2\"): then run this once for each. When they want conflicts solved on the way, let the card say so (\"If there are conflicts, I resolve them first, without asking you again.\"): their click then holds after that too"
    };
    // Refused once, it warned before the next two orders that "the command may ask again" (real
    // Claude, 12/26).
    let quiet = ". The card says all they need: no word in the chat about this command or its refusal, now or at a later order (\"it may ask you again\" is nothing they can use)";
    format!(
        "{waits}ask them on a card that names the PR: `capi ask create \"{question}\" --route-to user --options \"{verb}\" --options \"Leave it\"` (in their language), then run this again with their answer as --words{text}{draft}{several}{quiet}"
    )
}

/// The line in the chat, in Chinese or else in English.
fn line(action: Action, merged: bool, title: &str, url: &str, text: &str, zh: bool) -> String {
    let number = url.rsplit('/').next().unwrap_or_default();
    // Anybody can write a PR's title: it stays plain words inside the link.
    let title = title.replace(['[', ']', '`', '<', '>', '*', '\n', '\r'], " ");
    let link = format!("[#{number} {}]({url})", squeezed(&title));
    match (action, zh) {
        (Action::Approve, true) => format!("已 approve {link}"),
        (Action::Approve, false) => format!("Approved {link}"),
        (Action::Merge, true) if merged => format!("已合并 {link}"),
        (Action::Merge, false) if merged => format!("Merged {link}"),
        (Action::Merge, true) => format!("已让 GitHub 合并 {link}，还没合进去"),
        (Action::Merge, false) => format!("Asked GitHub to merge {link}; it is not merged yet"),
        (Action::Close, true) => format!("已关闭 {link}"),
        (Action::Close, false) => format!("Closed {link}"),
        (Action::Comment, true) => format!("已在 {link} 留言：\n\n{}", quote(text)),
        (Action::Comment, false) => format!("Commented on {link}:\n\n{}", quote(text)),
        (Action::Label, true) => format!("已给 {link} 加标签 `{text}`"),
        (Action::Label, false) => format!("Labelled {link} `{text}`"),
    }
}

pub(super) async fn gh(args: &[&str]) -> Result<Output, CaptainError> {
    let out = Box::pin(run_gh(args, &GhOptions::default())).await;
    if out.code == 0 {
        Ok(out)
    } else {
        Err(failed(&out))
    }
}

pub(super) async fn look(url: &str) -> Result<Seen, CaptainError> {
    let fields =
        "state,title,isDraft,headRefOid,baseRefName,headRefName,headRepository,headRepositoryOwner";
    let out = gh(&["pr", "view", url, "--json", fields]).await?;
    serde_json::from_str(&out.stdout)
        .map_err(|_| CaptainError::new(ErrorCode::Internal, "GitHub's answer could not be read"))
}

/// The open PRs of the repository of the one at `url`, with their titles; none when there are too many to be meant.
async fn open_prs(url: &str) -> Result<BTreeMap<String, String>, CaptainError> {
    #[derive(Deserialize)]
    struct Open {
        url: String,
        #[serde(default)]
        title: String,
    }
    const MANY: usize = 10;
    let repo = repo_of(url).ok_or_else(|| invalid("not a GitHub PR"))?;
    let limit = MANY.to_string();
    let args = ["pr", "list", "--repo", repo, "--state", "open"];
    let out = gh(&[&args[..], &["--json", "url,title", "--limit", &limit]].concat()).await?;
    let prs: Vec<Open> = serde_json::from_str(&out.stdout)
        .map_err(|_| CaptainError::new(ErrorCode::Internal, "GitHub's answer could not be read"))?;
    let all = prs.len() < MANY;
    Ok(prs
        .into_iter()
        .filter(|_| all)
        .map(|p| (p.url, p.title))
        .collect())
}

/// Merges `url` the way its repository does; whether it is merged now (a merge queue takes longer).
/// Quoll opens its own PRs as drafts (`own`), so the order to merge one makes it ready too.
pub(super) async fn merge(url: &str, seen: &Seen, own: bool) -> Result<bool, CaptainError> {
    let repo = repo_of(url).ok_or_else(|| invalid("not a GitHub PR"))?;
    let fields = "viewerDefaultMergeMethod,defaultBranchRef";
    let about = gh(&["repo", "view", repo, "--json", fields]).await?.stdout;
    let (Some(how), Ok(r)) = (How::of(&about), serde_json::from_str::<Repo>(&about)) else {
        return Err(CaptainError::new(
            ErrorCode::Internal,
            "GitHub did not say how this repository merges PRs",
        ));
    };
    if r.default_branch_ref.name != seen.base_ref_name {
        // It would go into another PR's branch and nowhere else, and still read as merged.
        return Err(conflict(format!(
            "this PR would be merged into {}, not into {}: tell the person and leave it to them",
            seen.base_ref_name, r.default_branch_ref.name
        )));
    }
    if seen.is_draft {
        if !own {
            return Err(conflict(
                "this PR is a draft that Quoll did not open: tell the person and leave it to them"
                    .to_owned(),
            ));
        }
        gh(&["pr", "ready", url]).await?;
    }
    let sha = seen.head_ref_oid.as_str();
    let done = gh(&["pr", "merge", url, how.flag(), "--match-head-commit", sha]).await;
    // One that timed out may have merged it.
    let merged = look(url).await.is_ok_and(|s| s.state == "MERGED");
    if !merged {
        done?;
    }
    Ok(merged)
}

impl Captain {
    pub async fn pr(&self, caller: Option<&str>, p: &PrOrder) -> Result<Value, CaptainError> {
        match self.carry_out(caller, p).await {
            Err(e) if is_offline(&e.body.message) => Err(self.when_back(p, e)),
            done => done,
        }
    }

    async fn carry_out(&self, caller: Option<&str>, p: &PrOrder) -> Result<Value, CaptainError> {
        let run = self.itself(caller, "only Quoll may pass on an order")?;
        if !is_pr(&p.url) {
            return Err(invalid("give the PR's full URL, https://…/pull/<number>"));
        }
        let text = p.text.as_deref().map(str::trim).unwrap_or_default();
        let needs_text = matches!(p.action, Action::Comment | Action::Label);
        if needs_text == text.is_empty() {
            return Err(invalid(
                "--text is the comment or the label, and only for those",
            ));
        }
        let begun = self.pr_orders.lock().await;
        // An order given now goes first: those words are newer.
        let (given, standing) = match self.ordered(p).await {
            Ok(given) => (given, None),
            Err(no) => match (self.kept_green(p)?, self.standing_order(p)?) {
                (Some(given), _) => (given, None),
                (None, Some(s)) => (s.given(), Some(s)),
                (None, None) => return Err(no),
            },
        };
        let source = given.source.as_str();
        let seen = look(&p.url).await?;
        let (action, url) = (p.action.name(), p.url.as_str());
        let row = format!("{DONE}{action} {url} {source}");
        let done = match begun.at(&row) {
            Some(at) => went_through(p.action, url, &seen.state, text, at).await?,
            None => false,
        };
        // GitHub takes comments on a PR that is over. An answer to a reviewer waited on its card while
        // the PR was merged, and was lost (real Claude, 12/26).
        if !done && seen.state != "OPEN" && p.action != Action::Comment {
            self.merge_green.over(url);
            let state = seen.state.to_lowercase();
            return Err(conflict(format!("this PR is already {state}")));
        }
        if let Some(said) = given.condition.as_ref().filter(|_| !done) {
            // A run of the checks that began since the last look went unseen for minutes, and so did
            // its end (real Claude, 12/26).
            if self
                .merge_green
                .keep(url, &given, &format!("{said} {}", p.words))
            {
                self.rt.bus.emit(&PrMoved);
            }
            self.passed_as_asked(url, &seen)?;
        }
        let own = self.opened(url)?;
        if let (Some(s), false) = (&standing, done) {
            self.ready_for(s, url, &seen.head_ref_oid).await?;
        }
        let was_on = seen.base_ref_name.clone();
        let seen = if !done && own && p.action == Action::Merge {
            pointed_at_main(url, seen).await?
        } else {
            seen
        };
        if let Some(s) = standing.as_ref().filter(|_| seen.base_ref_name != was_on) {
            self.ready_for(s, url, &seen.head_ref_oid).await?;
        }
        let judged =
            !done && standing.is_none() && matches!(p.action, Action::Merge | Action::Approve);
        if judged && self.grew_since(url, &seen, (&given, own)).await? {
            let why = "Not done: the PR has a commit from after the person's words.";
            return Err(conflict(why.to_owned()).with_hint(card_hint(p)));
        }
        begun.begin(&row, self.rt.clock.now_ms());
        let mut merged = done;
        match p.action {
            _ if done => {}
            Action::Merge => merged = self.merge_or_keep(p, &given, &seen, own).await?,
            Action::Approve => drop(gh(&["pr", "review", url, "--approve"]).await?),
            Action::Close => drop(gh(&["pr", "close", url]).await?),
            Action::Comment => {
                remember(&self.opts.home, text, self.rt.clock.now_ms());
                drop(gh(&["pr", "comment", url, &format!("--body={text}")]).await?);
            }
            Action::Label => {
                drop(gh(&["pr", "edit", url, &format!("--add-label={text}")]).await?);
            }
        }
        tracing::info!(
            action,
            url,
            source,
            done,
            "PR order of the person carried out"
        );
        if matches!(p.action, Action::Merge | Action::Close) {
            self.merge_green.over(url);
            self.rt.bus.emit(&PrMoved);
        }
        if p.action == Action::Comment {
            self.close_cards_for(url, text)?;
            close_answered(&self.store, url)?;
        }
        self.note(&run.id, &row);
        begun.over(&row);
        let zh = answer_in(&p.words, self.reply_language()) == ReplyLanguage::Zh;
        let said = line(p.action, merged, &seen.title, url, text, zh);
        self.say(&run.id, &said)?;
        Ok(json!({ "url": url, "action": action, "said": said, "source": source }))
    }

    /// The promise to merge it once it is done (`pr_promised.rs`).
    pub(super) fn standing_order(&self, p: &PrOrder) -> Result<Option<Standing>, CaptainError> {
        if p.action != Action::Merge {
            return Ok(None);
        }
        let words = squeezed(&p.words);
        let found = self.when_done(&p.url)?;
        let asked = found.filter(|s| !words.is_empty() && squeezed(&s.words).contains(&words));
        match asked.as_ref().and_then(|s| s.against.first()) {
            Some(later) => Err(CaptainError::new(
                ErrorCode::Forbidden,
                format!(
                    "Not done: they wrote since: {later}. If that is or may be about this task, ask them on a card. Only when it is plainly about something else, say so with `capi captain merge-when-done <task> --not-about '<those words>'`, then run this again"
                ),
            )),
            None => Ok(asked),
        }
    }

    /// The PRs the daemon opened for tasks.
    fn own_prs(&self) -> Result<Vec<String>, CaptainError> {
        let prs = self.store.query(|c| {
            c.artifact_list(&ArtifactListParams {
                kind: Some("pr".into()),
                ..ArtifactListParams::default()
            })
        })?;
        let own = prs.into_iter().filter(|a| a.created_by == "system");
        Ok(own.map(|a| a.ref_).collect())
    }

    /// The titles of the `open` PRs, each with the one of its task, which is what the person sees all
    /// day ("网站合了吧" for "重做网站首页", whose PR has an English title). With those of Quoll's open
    /// PRs in other repositories: a word that is in two of them names neither.
    fn with_task_titles(
        &self,
        open: &BTreeMap<String, String>,
    ) -> Result<BTreeMap<String, String>, CaptainError> {
        self.store.query(|c| {
            let prs = c.artifact_list(&ArtifactListParams {
                kind: Some("pr".into()),
                ..ArtifactListParams::default()
            })?;
            let mut titles = open.clone();
            for a in prs.iter().filter(|a| a.created_by == "system") {
                let here = repo_of(&a.ref_) == open.keys().next().and_then(|u| repo_of(u));
                if here && !open.contains_key(&a.ref_) || !here && is_over(c, &a.ref_)? {
                    continue;
                }
                let task = c.task_get(&a.task_id)?.task.task.title;
                let title = titles.entry(a.ref_.clone()).or_default();
                title.push('\n');
                title.push_str(&task);
            }
            Ok(titles)
        })
    }

    /// Whether work came after the person's words. A solved conflict they asked for is none, on their
    /// own PR as well when Quoll put it there.
    async fn grew_since(
        &self,
        url: &str,
        seen: &Seen,
        (given, own): (&Given, bool),
    ) -> Result<bool, CaptainError> {
        let ours = own || went_by_us(&self.opts.home, &seen.head_ref_oid);
        grew(&self.opts.home, url, seen, (given.at, given.solves && ours)).await
    }

    fn opened(&self, url: &str) -> Result<bool, CaptainError> {
        Ok(self.own_prs()?.iter().any(|u| u == url))
    }

    /// Whether the daemon opened a PR in the repository of the one at `url`.
    fn works_in(&self, url: &str) -> Result<bool, CaptainError> {
        let own = self.own_prs()?;
        Ok(repo_of(url).is_some_and(|r| own.iter().any(|u| repo_of(u) == Some(r))))
    }

    /// The chat agent's own run, when it is the caller.
    pub(super) fn itself(&self, caller: Option<&str>, no: &str) -> Result<Run, CaptainError> {
        let run = caller.map(|id| self.runs.get(id)).transpose()?;
        run.filter(|r| r.role == RunRole::Captain)
            .ok_or_else(|| CaptainError::new(ErrorCode::Forbidden, no))
    }

    /// The person's message or card that asks for `p`, when they wrote it, whether it says to solve
    /// conflicts first, and its words when they ask for it once the checks have passed.
    async fn ordered(&self, p: &PrOrder) -> Result<Given, CaptainError> {
        let mut page = self.history(&CaptainHistoryParams {
            cursor: None,
            limit: Some(200),
        })?;
        let answered = AskListParams {
            state: Some(AskState::Answered),
            route_to: Some("user".into()),
            ..AskListParams::default()
        };
        let mut cards = self.store.query(|c| c.ask_all(&answered))?;
        let right = as_corrected(&mut page.items, p);
        let p = right.as_ref().unwrap_or(p);
        let after = after_checks(&mut page.items, &mut cards, p);
        let p = after.as_ref().map_or(p, |a| &a.order);
        let now = self.rt.clock.now_ms();
        let mut found = order(
            &page.items,
            &cards,
            p,
            now,
            (&BTreeMap::new(), &BTreeMap::new()),
            (&BTreeSet::new(), false),
        );
        let alone = found.is_err() && self.store.query(|c| sees_only(c, &p.url))?;
        // Only of a repository Quoll works in: its name alone does not say whose it is.
        if found.is_err() && (alone || self.works_in(&p.url)?) {
            let open = open_prs(&p.url).await.unwrap_or_default();
            let own = self.own_prs()?.into_iter().collect();
            let titles = self.with_task_titles(&open)?;
            found = order(&page.items, &cards, p, now, (&open, &titles), (&own, alone));
        }
        if found.is_err()
            && let Some(id) = agreed(&page.items, &self.open_cards()?, p, now)
        {
            found = Ok(id);
        }
        let id = found.map_err(|why| {
            CaptainError::new(ErrorCode::Forbidden, format!("Not done: {why}."))
                .with_hint(card_hint(p))
        })?;
        let message = page.items.iter().find(|m| m.id == id);
        let card = cards.iter().find(|a| a.id == id);
        let at = message
            .map(|m| m.created_at.as_str())
            .or_else(|| card.and_then(|a| a.answered_at.as_deref()));
        let said = message
            .map(|m| m.body.as_str())
            .or_else(|| card.and_then(|a| a.answer.as_deref()));
        let at = at.and_then(ms_from_iso).unwrap_or_default();
        let solves = said.is_some_and(says_to_solve)
            || (message.is_none() && card.is_some_and(|a| promises_to_solve(&a.body)));
        // Only what they said later without one is free of it.
        let condition = (after
            .filter(|a| a.source == id || at <= a.at)
            .map(|a| a.said))
        .or_else(|| card.and_then(waits_for_checks));
        Ok(Given {
            source: id,
            at,
            solves,
            condition,
        })
    }
}

#[cfg(test)]
#[path = "pr_tests.rs"]
mod tests;
