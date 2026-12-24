//! The GitHub copy of a new repository: gh makes it and adds it as `origin`, the daemon pushes
//! `main` with the person's credentials. An agent's request is a Needs-you permission ask the
//! daemon writes (like the repo-outside-workspace ask): Allow makes it, either way the agent is
//! told. Its body carries what Allow applies, and only the daemon's own asks are read.

use std::path::Path;

use captain_adapters::Origin;
use captain_core::{Ask, AskKind, AskListParams, AskState, CreateAskParams};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::super::git::cmd::{GhOptions, GitOptions, git_ok, run_gh};
use super::{NewRepos, Remote, RemoteState};
use crate::caller::Caller;
use crate::events::Committed;
use crate::run_control::short_id;

const LEAD: &str = "New GitHub repository:";
const BY: &str = "Asked by: ";
const NAME: &str = "Repository: ";
const VISIBILITY: &str = "Visibility: ";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubAsk {
    pub name: String,
    pub public: bool,
    /// The asking caller's actor: `captain` or `run:<id>`.
    pub by: String,
}

fn visibility(public: bool) -> &'static str {
    if public { "public" } else { "private" }
}

#[must_use]
pub fn body(caller: &Caller, name: &str, public: bool, path: &Path) -> String {
    let who = if caller.actor == "captain" {
        "Quoll".to_owned()
    } else {
        caller.actor.clone()
    };
    [
        format!(
            "{LEAD} {who} wants a {} copy of the repository {name} ({}) on GitHub.",
            visibility(public),
            path.display()
        ),
        "Allow runs `gh repo create` under your GitHub account and pushes main to it as origin; finished trees then open PRs there. Deny keeps it on this computer only (finished trees land on its main).".to_owned(),
        String::new(),
        format!("{BY}{}", caller.actor),
        format!("{VISIBILITY}{}", visibility(public)),
        format!("{NAME}{name}"),
    ]
    .join("\n")
}

#[must_use]
pub fn parse(ask: &Ask) -> Option<GithubAsk> {
    if ask.kind != AskKind::Permission
        || ask.author != "system"
        || ask.run_id.is_some()
        || !ask.body.starts_with(LEAD)
    {
        return None;
    }
    let mut lines = ask.body.lines().rev();
    let name = lines.next()?.strip_prefix(NAME)?.to_owned();
    let public = lines.next()?.strip_prefix(VISIBILITY)? == "public";
    let by = lines.next()?.strip_prefix(BY)?.to_owned();
    Some(GithubAsk { name, public, by })
}

/// Asks the person answered in this batch.
pub(super) fn answered(batch: &Committed) -> Vec<String> {
    batch
        .0
        .iter()
        .filter(|e| {
            e.entity == "ask"
                && e.json.get("type").and_then(Value::as_str) == Some("ask.answered")
                && e.json.get("actor").and_then(Value::as_str) == Some("user")
        })
        .map(|e| e.entity_id.clone())
        .collect()
}

impl NewRepos {
    pub(super) fn ask_remote(
        &self,
        caller: &Caller,
        name: &str,
        public: bool,
    ) -> Result<Remote, CaptainError> {
        // One open ask per repository: an agent that asks again does not stack them.
        let open = self.store.query(|c| {
            c.ask_all(&AskListParams {
                state: Some(AskState::Open),
                ..AskListParams::default()
            })
        })?;
        if let Some(a) = open
            .iter()
            .find(|a| parse(a).is_some_and(|g| g.name == name))
        {
            return Ok(Remote {
                state: RemoteState::Asked,
                url: None,
                ask_id: Some(a.id.clone()),
                error: None,
            });
        }
        let p = CreateAskParams {
            goes_on_with: None,
            reason: None,
            options: Vec::new(),
            body: body(caller, name, public, &self.path_of(name)),
            task_id: None,
            run_id: None,
            kind: Some(AskKind::Permission),
            route_to: Some("user".into()),
            request_id: None,
        };
        let id = self
            .store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))?
            .ask
            .id;
        Ok(Remote {
            state: RemoteState::Asked,
            url: None,
            ask_id: Some(id),
            error: None,
        })
    }

    /// Never fails the call: the local repository is made either way, and the result says why
    /// GitHub did not work (most often gh is not signed in).
    pub(super) async fn make_remote(&self, path: &Path, name: &str, public: bool) -> Remote {
        match self.github(path, name, public).await {
            Ok(url) => Remote {
                state: RemoteState::Created,
                url: Some(url),
                ask_id: None,
                error: None,
            },
            Err(e) => Remote {
                state: RemoteState::Failed,
                url: None,
                ask_id: None,
                error: Some(e),
            },
        }
    }

    async fn github(&self, path: &Path, name: &str, public: bool) -> Result<String, String> {
        let opts = self.worktrees.git_options(path);
        let vis = format!("--{}", visibility(public));
        let path_s = path.to_string_lossy();
        let out = run_gh(
            &[
                "repo", "create", name, &vis, "--source", &path_s, "--remote", "origin",
            ],
            &GhOptions {
                cwd: Some(path),
                env: opts.env.clone(),
                git_pin: opts.pin.clone(),
                ..GhOptions::default()
            },
        )
        .await;
        if out.code != 0 {
            let why = out.stderr.trim();
            return Err(format!(
                "gh repo create failed: {}",
                if why.is_empty() { "no output" } else { why }
            ));
        }
        let url = out
            .stdout
            .lines()
            .map(str::trim)
            .find(|l| l.starts_with("https://"))
            .unwrap_or_default()
            .to_owned();
        let push = GitOptions {
            network: true,
            ..opts
        };
        Box::pin(git_ok(
            path,
            &["push", "--quiet", "-u", "origin", "main"],
            &push,
        ))
        .await
        .map_err(|e| format!("made on GitHub ({url}) but the push failed: {e}"))?;
        Ok(url)
    }

    pub(super) async fn on_answer(&self, ask_id: &str) -> Result<(), CaptainError> {
        let ask = self.store.query(|c| c.ask_get(ask_id))?.ask;
        let Some(g) = parse(&ask) else {
            return Ok(());
        };
        let outcome = if ask.answer.as_deref() == Some("allow") {
            let path = self.path_of(&g.name);
            let r = self.make_remote(&path, &g.name, g.public).await;
            match (r.state, r.url, r.error) {
                (RemoteState::Created, Some(url), _) => {
                    format!(
                        "The user allowed it: {} is on GitHub at {url}, as origin, with its main branch (README.md and its commits) pushed.",
                        g.name
                    )
                }
                (_, _, e) => format!(
                    "The user allowed it, but it failed: {}. {} stays on this computer only.",
                    e.unwrap_or_default(),
                    g.name
                ),
            }
        } else {
            format!(
                "The user did not allow it: {} stays on this computer only.",
                g.name
            )
        };
        let text = format!(
            "[Quoll] Your request for a GitHub copy of {} (ask {}): {outcome}",
            g.name,
            short_id(&ask.id)
        );
        let rc = self.rt.run_control();
        let told = if g.by == "captain" {
            rc.notify_captain(&text).await
        } else if let Some(run) = g.by.strip_prefix("run:") {
            rc.send_to_run(run, &text, Origin::System).await.map(|_| ())
        } else {
            Ok(())
        };
        if let Err(e) = told {
            tracing::warn!(ask = ask_id, error = %e, "could not tell the agent about its GitHub ask");
        }
        Ok(())
    }
}
