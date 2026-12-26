//! Which remote a repository's work goes to. It was always `origin`: a clone made with another name
//! (`git clone -o github`) counted as having no remote, and finished work landed on the local
//! default branch where the person expected a PR (exploratory MR43, 12/23).

use std::path::Path;

use captain_protocol::{CaptainError, ErrorCode};

use super::Worktrees;
use super::restack::BY_PUSH;
use crate::domains::git::cmd::{GitOptions, git};
use crate::domains::proc::Output;

const ORIGIN: &str = "origin";

/// Where a repository's work can go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Remote {
    /// `origin`, the only one, or the one `remote.pushDefault` names.
    Is {
        name: String,
        only: bool,
    },
    /// Several, none of them called origin: the person's to say.
    Unclear(Vec<String>),
    Missing,
}

/// From `git config --get-regexp`: every remote with an address, and `remote.pushDefault`. Not `git
/// remote`: it also lists one that the person's own settings only configure (`remote.origin.prune`).
fn pick(config: &str) -> Remote {
    let mut names: Vec<&str> = Vec::new();
    let mut default = None;
    for (key, value) in config.lines().filter_map(|l| l.split_once(' ')) {
        let Some(key) = key.strip_prefix("remote.") else {
            continue;
        };
        if key == "pushdefault" {
            default = Some(value);
        } else if let Some((name, _)) = key.rsplit_once('.')
            && !names.contains(&name)
        {
            names.push(name);
        }
    }
    let only = names.len() == 1;
    let one = |name: &str| Remote::Is {
        name: name.to_owned(),
        only,
    };
    match names.as_slice() {
        [] => Remote::Missing,
        all if all.contains(&ORIGIN) => one(ORIGIN),
        [name] => one(name),
        all => default.filter(|d| all.contains(d)).map_or_else(
            || Remote::Unclear(all.iter().map(|&n| n.to_owned()).collect()),
            one,
        ),
    }
}

impl Worktrees {
    /// An error when git could not say: taken for "none", finished work would land on main where
    /// the person expects a PR.
    pub async fn remote(&self, repo: &Path) -> Result<Remote, CaptainError> {
        let keys = r"^remote\.(pushdefault|.*\.(url|pushurl))$";
        let r = self.raw(repo, &["config", "--get-regexp", keys]).await;
        // 1: no such key.
        if !matches!(r.code, 0 | 1) {
            let why = r.stderr.trim();
            return Err(CaptainError::new(
                ErrorCode::Internal,
                format!("could not read the remotes of {}: {why}", repo.display()),
            ));
        }
        Ok(pick(&r.stdout))
    }

    /// The remote's name for git; `origin` when there is none, which git then says.
    pub async fn remote_name(&self, repo: &Path) -> String {
        match self.remote(repo).await {
            Ok(Remote::Is { name, .. }) => name,
            _ => ORIGIN.to_owned(),
        }
    }

    /// The ref for the remote's copy of `branch`, as last seen.
    pub async fn remote_ref(&self, repo: &Path, branch: &str) -> String {
        format!("refs/remotes/{}/{branch}", self.remote_name(repo).await)
    }

    /// Pushes `branch`, never forced. A clone of one branch (`git clone --depth 1`) notes no other
    /// one it pushes, and what Quoll has sent is known by that note only: it could not tell that a
    /// version picked from an eval had gone out (exploratory test 12/25).
    pub async fn push(&self, repo: &Path, branch: &str) -> Output {
        let opts = GitOptions {
            network: true,
            ..self.git_options(repo)
        };
        let (full, theirs) = (
            format!("refs/heads/{branch}"),
            self.remote_ref(repo, branch).await,
        );
        let at = async |r#ref: &str| {
            let r = self
                .raw(repo, &["rev-parse", "--verify", "--quiet", r#ref])
                .await;
            r.stdout.trim().to_owned()
        };
        let (tip, before) = (at(&full).await, at(&theirs).await);
        let remote = self.remote_name(repo).await;
        let spec = format!("{full}:{full}");
        let out = Box::pin(git(repo, &["push", &remote, &spec], &opts)).await;
        if out.code == 0 && before != tip && at(&theirs).await == before {
            let args = [
                "update-ref",
                "--create-reflog",
                "-m",
                BY_PUSH,
                &theirs,
                &tip,
            ];
            let set = self.raw(repo, &args).await;
            if set.code != 0 {
                tracing::warn!(branch, why = set.stderr.trim(), "a push was not noted");
            }
        }
        out
    }

    /// Pushes the commit `sha` to `branch` on the remote, never forced: git refuses it when that has
    /// commits `sha` lacks.
    pub async fn push_commit(&self, repo: &Path, sha: &str, branch: &str) -> Output {
        let opts = GitOptions {
            network: true,
            ..self.git_options(repo)
        };
        let remote = self.remote_name(repo).await;
        let spec = format!("{sha}:refs/heads/{branch}");
        Box::pin(git(repo, &["push", &remote, &spec], &opts)).await
    }

    /// `gh`'s name of the repository (`GH_REPO`), where its own guess between several remotes could
    /// be another one than Captain pushes to.
    pub async fn gh_repo(&self, repo: &Path) -> Option<String> {
        let Ok(Remote::Is { name, only: false }) = self.remote(repo).await else {
            return None;
        };
        if name == ORIGIN {
            return None;
        }
        let url = self
            .raw(repo, &["remote", "get-url", "--push", &name])
            .await;
        gh_name(url.stdout.trim())
    }
}

/// `[host/]owner/name` of a remote's address.
fn gh_name(url: &str) -> Option<String> {
    let at = match url.split_once("://") {
        Some((_, rest)) => rest.to_owned(),
        // `git@github.com:owner/name.git`
        None => url.replacen(':', "/", 1),
    };
    let at = at.rsplit_once('@').map_or(at.as_str(), |(_, a)| a);
    let at = at.trim_end_matches('/').trim_end_matches(".git");
    let parts: Vec<&str> = at.split('/').collect();
    let [host, owner, name] = parts.as_slice() else {
        return None;
    };
    let host = host.split(':').next().unwrap_or(host);
    (!host.is_empty() && !owner.is_empty() && !name.is_empty())
        .then(|| format!("{host}/{owner}/{name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is(name: &str, only: bool) -> Remote {
        Remote::Is {
            name: name.into(),
            only,
        }
    }

    #[test]
    fn the_only_one_whatever_its_name_and_origin_before_others() {
        assert_eq!(pick(""), Remote::Missing);
        assert_eq!(
            pick("remote.github.url git@github.com:a/b.git\n"),
            is("github", true)
        );
        assert_eq!(
            pick("remote.my.fork.url u\nremote.my.fork.pushurl v"),
            is("my.fork", true)
        );
        let two = "remote.mine.url u\nremote.theirs.url v\n";
        assert_eq!(
            pick(two),
            Remote::Unclear(vec!["mine".into(), "theirs".into()])
        );
        assert_eq!(
            pick(&format!("{two}remote.origin.url w")),
            is("origin", false)
        );
        assert_eq!(
            pick(&format!("{two}remote.pushdefault theirs")),
            is("theirs", false)
        );
        let elsewhere = format!("{two}remote.pushdefault elsewhere");
        assert!(matches!(pick(&elsewhere), Remote::Unclear(_)));
    }

    #[test]
    fn a_remotes_address_gives_ghs_name() {
        for url in [
            "git@github.com:acme/app.git",
            "https://github.com/acme/app",
            "https://me@github.com/acme/app.git/",
            "ssh://git@github.com:22/acme/app.git",
        ] {
            assert_eq!(
                gh_name(url).as_deref(),
                Some("github.com/acme/app"),
                "{url}"
            );
        }
        assert_eq!(gh_name("/srv/git/app.git"), None);
    }
}
