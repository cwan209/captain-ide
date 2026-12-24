//! `captain.readPr` (1.68): what a PR says and changes, for the chat agent to answer a question about
//! it. It has no network of its own, so such a question became a task with a leader on Opus.

use serde::Deserialize;
use serde_json::{Value, json};

use super::Captain;
use super::pr::{gh, invalid};
use crate::domains::captain::pr_words::is_pr;
use captain_protocol::{CaptainError, ErrorCode};

/// Together they stay under what Claude shows of one command's output (30,000 characters).
const BODY_MAX: usize = 6_000;
const COMMENT_MAX: usize = 1_000;
/// Of all comments together, and never fewer than the newest one.
const COMMENTS_MAX: usize = 6_000;
const FILES_MAX: usize = 40;
const DIFF_MAX: usize = 14_000;

const FIELDS: &str = "title,body,state,isDraft,author,baseRefName,headRefName,additions,deletions,changedFiles,files,comments,reviews";

/// The comments on lines of the code. `gh pr view` leaves them out, and what a reviewer objects to
/// mostly stands there: "did anyone object?" was answered with no (exploratory HS154, 12/24).
const ON_LINES: &str = "query($url: URI!) { resource(url: $url) { ... on PullRequest {
  reviewThreads(last: 50) { totalCount nodes { isResolved path line
    comments(first: 20) { totalCount nodes { author { login } body createdAt } } } } } } }";

#[derive(Debug, Deserialize)]
pub struct ReadPr {
    pub url: String,
    #[serde(default)]
    pub diff: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Seen {
    title: String,
    body: String,
    state: String,
    is_draft: bool,
    author: Option<Author>,
    base_ref_name: String,
    head_ref_name: String,
    additions: u64,
    deletions: u64,
    changed_files: usize,
    files: Vec<File>,
    comments: Vec<Comment>,
    reviews: Vec<Comment>,
}

#[derive(Debug, Deserialize)]
struct Author {
    login: String,
}

#[derive(Debug, Deserialize)]
struct File {
    path: String,
    additions: u64,
    deletions: u64,
}

#[derive(Debug, Deserialize)]
struct Comment {
    author: Option<Author>,
    body: String,
    /// `submittedAt` on a review; a pending one has none.
    #[serde(alias = "submittedAt", rename = "createdAt")]
    at: Option<String>,
    /// Of a review.
    #[serde(default)]
    state: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page<T> {
    total_count: usize,
    nodes: Vec<T>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Thread {
    is_resolved: bool,
    path: String,
    line: Option<u64>,
    comments: Page<Comment>,
}

/// What `gh api graphql` answers to [`ON_LINES`], and whether that is all of it.
fn on_lines(answer: &str) -> Option<(Vec<Comment>, bool)> {
    let answer: Value = serde_json::from_str(answer).ok()?;
    let threads = answer.pointer("/data/resource/reviewThreads")?;
    let threads: Page<Thread> = serde_json::from_value(threads.clone()).ok()?;
    let mut whole = threads.total_count == threads.nodes.len();
    let mut out = Vec::new();
    for t in threads.nodes {
        whole &= t.comments.total_count == t.comments.nodes.len();
        let line = t.line.map(|l| format!(":{l}")).unwrap_or_default();
        let settled = if t.is_resolved { ", resolved" } else { "" };
        for c in t.comments.nodes {
            let body = format!("[{}{line}{settled}] {}", t.path, c.body);
            out.push(Comment { body, ..c });
        }
    }
    Some((out, whole))
}

/// What a comment says; `None` when that is nothing. A review can object without a word of its own.
fn words(c: &Comment) -> Option<String> {
    let verdict = match c.state.as_deref() {
        Some("CHANGES_REQUESTED") => "[requested changes]",
        Some("APPROVED") => "[approved]",
        _ => "",
    };
    let said = format!("{verdict} {}", c.body.trim());
    Some(said.trim().to_owned()).filter(|s| !s.is_empty())
}

/// GitHub shows somebody whose account is gone as "ghost".
fn login(author: Option<Author>) -> String {
    author.map_or_else(|| "ghost".to_owned(), |a| a.login)
}

/// The first `max` characters of `text`, and whether that is less than all.
fn cut(text: &str, max: usize) -> (&str, bool) {
    match text.char_indices().nth(max) {
        Some((at, _)) => (text.get(..at).unwrap_or(text), true),
        None => (text, false),
    }
}

/// `lines`: the comments on the code, and whether they are all; `None` when they could not be read.
fn shown(url: &str, seen: Seen, lines: Option<(Vec<Comment>, bool)>, diff: Option<&str>) -> Value {
    let mut not_whole = Vec::new();
    let (body, short) = cut(&seen.body, BODY_MAX);
    if short {
        not_whole.push("body");
    }
    if seen.files.len().min(FILES_MAX) < seen.changed_files {
        not_whole.push("files");
    }
    let files: Vec<Value> = seen
        .files
        .iter()
        .take(FILES_MAX)
        .map(|f| json!({ "path": f.path, "additions": f.additions, "deletions": f.deletions }))
        .collect();
    let mut short = !lines.as_ref().is_some_and(|(_, whole)| *whole);
    let lines = lines.map(|(l, _)| l).unwrap_or_default();
    let mut said: Vec<Comment> = seen.comments;
    said.extend(seen.reviews.into_iter().chain(lines));
    said.sort_by(|a, b| b.at.cmp(&a.at));
    // The newest say how it stands.
    let mut left = COMMENTS_MAX;
    let mut comments = Vec::new();
    for c in said {
        let Some(words) = words(&c) else { continue };
        let (body, less) = cut(&words, COMMENT_MAX);
        short |= less;
        let long = body.chars().count();
        if long > left {
            short = true;
            break;
        }
        left -= long;
        comments.push(
            json!({ "author": login(c.author), "at": c.at.unwrap_or_default(), "body": body }),
        );
    }
    comments.reverse();
    if short {
        not_whole.push("comments");
    }
    let state = if seen.is_draft && seen.state == "OPEN" {
        "draft".to_owned()
    } else {
        seen.state.to_lowercase()
    };
    let mut out = json!({
        "url": url,
        "title": seen.title,
        "state": state,
        "author": login(seen.author),
        "base": seen.base_ref_name,
        "head": seen.head_ref_name,
        "body": body,
        "additions": seen.additions,
        "deletions": seen.deletions,
        "changedFiles": seen.changed_files,
        "files": files,
        "comments": comments,
    });
    if let Some(diff) = diff {
        let (diff, short) = cut(diff, DIFF_MAX);
        out["diff"] = json!(diff);
        if short {
            not_whole.push("diff");
        }
    }
    out["cut"] = json!(not_whole);
    out
}

impl Captain {
    pub async fn read_pr(&self, caller: Option<&str>, p: &ReadPr) -> Result<Value, CaptainError> {
        self.itself(caller, "only Quoll reads a PR this way; use `gh pr view`")?;
        if !is_pr(&p.url) {
            return Err(invalid("give the PR's full URL, https://…/pull/<number>"));
        }
        let out = gh(&["pr", "view", &p.url, "--json", FIELDS]).await?;
        let seen: Seen = serde_json::from_str(&out.stdout).map_err(|_| {
            CaptainError::new(ErrorCode::Internal, "GitHub's answer could not be read")
        })?;
        let diff = if p.diff {
            Some(gh(&["pr", "diff", &p.url]).await?.stdout)
        } else {
            None
        };
        let host = p.url.split('/').nth(2).unwrap_or("github.com");
        let (query, url) = (format!("query={ON_LINES}"), format!("url={}", p.url));
        let ask = [
            "api",
            "graphql",
            "--hostname",
            host,
            "-f",
            &query,
            "-f",
            &url,
        ];
        let lines = gh(&ask).await.ok().and_then(|o| on_lines(&o.stdout));
        Ok(shown(&p.url, seen, lines, diff.as_deref()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(body: &str, files: usize) -> Seen {
        let file =
            |i: usize| json!({"path": format!("src/{i}.rs"), "additions": 1, "deletions": 0});
        serde_json::from_value(json!({
            "title": "Spacing", "body": body, "state": "OPEN", "isDraft": true,
            "author": {"login": "ada"}, "baseRefName": "main", "headRefName": "spacing",
            "additions": 9, "deletions": 2, "changedFiles": files,
            "files": (0..files).map(file).collect::<Vec<_>>(),
            "comments": [{"author": null, "body": "Second", "createdAt": "2026-12-24T02:00:00Z"}],
            "reviews": [
                {"author": {"login": "bob"}, "body": "First", "submittedAt": "2026-12-24T01:00:00Z"},
                {"author": {"login": "bob"}, "body": "", "submittedAt": "2026-12-24T03:00:00Z"},
            ],
        }))
        .unwrap()
    }

    #[test]
    fn a_small_pr_is_shown_whole() {
        let v = shown("u", seen("Why", 2), Some((Vec::new(), true)), None);
        assert_eq!((&v["state"], &v["cut"]), (&json!("draft"), &json!([])));
        assert_eq!(v["comments"][0]["body"], "First");
        assert_eq!(v["comments"][1]["author"], "ghost");
        assert_eq!(v["comments"].as_array().unwrap().len(), 2);
        assert!(v.get("diff").is_none());
    }

    #[test]
    fn long_parts_are_cut_and_said_to_be() {
        let v = shown(
            "u",
            seen(&"字".repeat(BODY_MAX + 1), 60),
            Some((Vec::new(), true)),
            Some(&"é".repeat(DIFF_MAX + 1)),
        );
        assert_eq!(v["cut"], json!(["body", "files", "diff"]));
        assert_eq!(v["body"].as_str().unwrap().chars().count(), BODY_MAX);
        assert_eq!(v["files"].as_array().unwrap().len(), FILES_MAX);
        assert_eq!(v["changedFiles"], 60);
    }
    #[test]
    fn an_objection_on_a_line_or_without_words_is_told() {
        let mut pr = seen("Why", 1);
        let review = json!({"author": {"login": "eve"}, "body": "", "state": "CHANGES_REQUESTED",
            "submittedAt": "2026-12-24T04:00:00Z"});
        pr.reviews.push(serde_json::from_value(review).unwrap());
        let on = |path: &str, resolved: bool, body: &str| {
            json!({"isResolved": resolved, "path": path, "line": 7, "comments": {"totalCount": 1,
                "nodes": [{"author": {"login": "eve"}, "body": body,
                    "createdAt": "2026-12-24T05:00:00Z"}]}})
        };
        let answer = |total: usize| {
            let nodes = [on("a.rs", false, "Leaks"), on("b.rs", true, "Typo")];
            let threads = json!({"totalCount": total, "nodes": nodes});
            json!({"data": {"resource": {"reviewThreads": threads}}}).to_string()
        };
        let v = shown("u", pr, on_lines(&answer(2)), None);
        let said = v["comments"].as_array().unwrap().iter();
        let said: Vec<&str> = said.map(|c| c["body"].as_str().unwrap()).collect();
        assert_eq!(said[..3], ["First", "Second", "[requested changes]"]);
        assert!(said.contains(&"[a.rs:7] Leaks") && said.contains(&"[b.rs:7, resolved] Typo"));
        assert_eq!(v["cut"], json!([]));

        // Some missing, or none read at all: it says that it did not see them all.
        for lines in [on_lines(&answer(60)), on_lines("{}")] {
            assert_eq!(
                shown("u", seen("Why", 1), lines, None)["cut"],
                json!(["comments"])
            );
        }
    }
}
