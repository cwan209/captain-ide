//! The default GitHub watch (§14.4, the old PR Watcher) and the ask a broken source raises.

use std::path::Path;

use captain_core::{AddSourceParams, AddWatchParams, Source, SourceKindName};
use captain_protocol::CaptainError;
use serde_json::{Map, json};

use crate::store::Store;

/// PR kinds the global subscription turns into Needs-you items.
pub const GLOBAL_PR_KINDS: [&str; 5] = [
    "pr.ci_failed",
    "pr.changes_requested",
    "pr.approved",
    "pr.commented",
    "pr.conflict",
];

/// Whether this home adds `gh-mine` on first start. gh's login is per machine (keychain), not
/// per `CAPTAIN_HOME`: a test home on the Mac mini filled its Needs you with Luke's real PRs
/// (#182). So only the default home watches by default; any other needs `CAPTAIN_GITHUB_WATCH=1`.
#[must_use]
pub fn github_watch(
    test: bool,
    flag: Option<&str>,
    home: &Path,
    default_home: Option<&Path>,
) -> bool {
    if test {
        return false;
    }
    match flag {
        Some("0") => false,
        Some("1") => true,
        _ => default_home.is_some_and(|d| d == home),
    }
}

/// First start only: add `gh-mine` (every open PR of the gh user) and a global subscription that
/// puts its changes in Needs you. A marker file records that it ran, so a source the person
/// removed stays removed.
pub fn seed_github_watch(store: &Store, marker: &Path) {
    if marker.exists() {
        return;
    }
    match seed(store) {
        Ok(now) => {
            if let Err(err) = write_marker(marker, &now) {
                tracing::error!(error = %err, "could not record the GitHub watch seed");
            } else {
                tracing::info!("added gh-mine and the global PR subscription");
            }
        }
        Err(err) => tracing::error!(error = %err, "could not add the default GitHub source"),
    }
}

fn seed(store: &Store) -> Result<String, CaptainError> {
    let existing =
        store.query(|c| Ok(c.source_list()?.into_iter().find(|s| s.name == "gh-mine")))?;
    let source: Source = if let Some(s) = existing {
        s
    } else {
        let p = AddSourceParams {
            name: "gh-mine".into(),
            kind: SourceKindName::GithubPr,
            config: Some(Map::new()),
            watch: None,
            interval_sec: None,
        };
        store
            .command_as("system", |c, ctx| c.source_add(ctx, &p))?
            .source
    };
    let matcher = json!({
        "kind": { "in": GLOBAL_PR_KINDS },
        // The person's own comments (and their agents', same gh login) aren't news.
        "any": [{ "data.self": { "exists": false } }, { "data.self": { "eq": false } }],
    });
    let p = AddWatchParams {
        task_id: None,
        source: Some(source.name),
        matcher: matcher.as_object().cloned().unwrap_or_default(),
        actions: vec![json!({ "do": "ask_user" })],
        until: Some("forever".into()),
    };
    let w = store.command_as("system", |c, ctx| c.watch_add(ctx, &p))?;
    Ok(w.subscription.created_at)
}

fn write_marker(marker: &Path, now: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut f = opts.open(marker)?;
    writeln!(f, "{now}")
}

pub(super) fn broken_lead(name: &str) -> String {
    format!("Source {name} keeps failing to poll: ")
}

/// The ask raised once when a source starts failing every poll (§14.3).
#[must_use]
pub fn broken_source_ask(source: &Source, error: &str) -> String {
    let n = &source.name;
    format!(
        "{}{error}\nCaptain retries with backoff (at most hourly). After fixing it (for github-pr usually `gh auth status`), `capi source poll {n}` checks now; `capi source set {n} --no-enabled` silences it.",
        broken_lead(n)
    )
}
