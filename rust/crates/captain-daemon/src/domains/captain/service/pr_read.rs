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
const COMMENTS_MAX: usize = 6;
const FILES_MAX: usize = 40;
const DIFF_MAX: usize = 14_000;

const FIELDS: &str = "title,body,state,isDraft,author,baseRefName,headRefName,additions,deletions,changedFiles,files,comments,reviews";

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

fn shown(url: &str, seen: Seen, diff: Option<&str>) -> Value {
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
    let mut said: Vec<Comment> = seen.comments.into_iter().chain(seen.reviews).collect();
    said.retain(|c| !c.body.trim().is_empty());
    said.sort_by(|a, b| a.at.cmp(&b.at));
    // The newest say how it stands.
    let older = said.len().saturating_sub(COMMENTS_MAX);
    let mut short = older > 0;
    let comments: Vec<Value> = said
        .into_iter()
        .skip(older)
        .map(|c| {
            let (body, less) = cut(&c.body, COMMENT_MAX);
            short |= less;
            json!({ "author": login(c.author), "at": c.at.unwrap_or_default(), "body": body })
        })
        .collect();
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
        Ok(shown(&p.url, seen, diff.as_deref()))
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
        let v = shown("u", seen("Why", 2), None);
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
            Some(&"é".repeat(DIFF_MAX + 1)),
        );
        assert_eq!(v["cut"], json!(["body", "files", "diff"]));
        assert_eq!(v["body"].as_str().unwrap().chars().count(), BODY_MAX);
        assert_eq!(v["files"].as_array().unwrap().len(), FILES_MAX);
        assert_eq!(v["changedFiles"], 60);
    }
}
