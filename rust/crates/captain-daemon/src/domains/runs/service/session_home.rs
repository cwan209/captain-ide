//! Claude keeps a session in its config directory, and `--resume` looks only there. A daemon that
//! was started with another `$CLAUDE_CONFIG_DIR` than the one before it (from a terminal that sets
//! it, then by launchd or the app, which do not know it) found none of its agents' sessions: each
//! lost its conversation (12/23). So before a resume the session is looked up in the other config
//! directories of this machine too, and copied to where Claude will look.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use captain_adapters::Adapter;
use captain_core::Run;
use serde_json::Value;

use super::Runs;
use crate::runtime::private_dir;

/// The config directories this home's agents have run with. Among the runs, which the sandbox keeps
/// agents out of: sessions are copied from the directories it names.
const KNOWN: &str = "claude-config-dirs.json";
const CONFIG_DIR: &str = "CLAUDE_CONFIG_DIR";

struct Found {
    path: PathBuf,
    size: u64,
    at: SystemTime,
}

fn found(path: PathBuf) -> Option<Found> {
    let meta = fs::metadata(&path).ok().filter(fs::Metadata::is_file)?;
    Some(Found {
        size: meta.len(),
        at: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        path,
    })
}

fn subdirs(dir: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
}

/// The session `file` under `projects`, whichever project it is kept for: Claude finds it from any
/// directory, and moves it when the agent enters a worktree of its own.
fn newest_in(projects: &Path, file: &OsStr) -> Option<Found> {
    subdirs(projects)
        .filter_map(|p| found(p.join(file)))
        .max_by_key(|f| f.at)
}

fn known(runs_dir: &Path) -> BTreeSet<PathBuf> {
    fs::read(runs_dir.join(KNOWN))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// The directories that hold sessions among the paths `v` names. A run's settings list Claude's own
/// directory with what the sandbox protects: also those written before `KNOWN` was kept.
fn named_in(v: &Value, out: &mut BTreeSet<PathBuf>) {
    match v {
        Value::String(s) if s.starts_with('/') && Path::new(s).join("projects").is_dir() => {
            out.insert(PathBuf::from(s));
        }
        Value::Array(a) => a.iter().for_each(|v| named_in(v, out)),
        Value::Object(o) => o.values().for_each(|v| named_in(v, out)),
        _ => {}
    }
}

fn named_by_run(run_dir: &Path) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    if let Some(v) = fs::read(run_dir.join("claude-settings.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
    {
        named_in(&v, &mut out);
    }
    out
}

/// Where else on this machine Claude may have kept it: directories this home used before, the
/// default one, and the usual names for a second one (`~/.claude-work`).
fn other_dirs(runs_dir: &Path, user_home: Option<&Path>) -> BTreeSet<PathBuf> {
    let mut dirs = known(runs_dir);
    if let Some(h) = user_home {
        dirs.insert(h.join(".config/claude"));
        dirs.extend(subdirs(h).filter(|p| {
            p.file_name()
                .and_then(OsStr::to_str)
                .is_some_and(|n| n.starts_with(".claude"))
        }));
    }
    dirs
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from)? {
        let e = e?;
        let target = to.join(e.file_name());
        let kind = e.file_type()?;
        if kind.is_dir() {
            copy_tree(&e.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(e.path(), &target)?;
        }
    }
    Ok(())
}

/// The original stays where it is. The sub-agents' logs and kept tool output lie in a directory
/// beside the session, named after it.
fn copy_session(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(dir) = to.parent() {
        fs::create_dir_all(dir)?;
    }
    let beside = from.with_extension("");
    if beside.is_dir() {
        copy_tree(&beside, &to.with_extension(""))?;
    }
    // Renamed into place, so that Claude never reads half a session.
    let part = to.with_extension("jsonl.part");
    fs::copy(from, &part)?;
    fs::rename(&part, to)
}

/// Makes sure Claude, started with `env`, finds the session of `log`. Returns where it was copied
/// from. A copy here that is older and shorter than one elsewhere is what an earlier switch left.
fn bring(log: &Path, elsewhere: &BTreeSet<PathBuf>) -> io::Result<Option<PathBuf>> {
    let (Some(file), Some(projects)) = (log.file_name(), log.parent().and_then(Path::parent))
    else {
        return Ok(None);
    };
    let here = newest_in(projects, file);
    let there = elsewhere
        .iter()
        .map(|d| d.join("projects"))
        .filter(|p| p != projects)
        .filter_map(|p| newest_in(&p, file))
        .max_by_key(|f| f.at);
    let Some(there) = there else { return Ok(None) };
    if here
        .as_ref()
        .is_some_and(|h| h.at >= there.at || h.size >= there.size)
    {
        return Ok(None);
    }
    copy_session(&there.path, here.as_ref().map_or(log, |h| &h.path))?;
    Ok(Some(there.path))
}

impl Runs {
    /// Before the session of run `from` is resumed by a process that will run with `env` in `cwd`.
    pub(super) async fn bring_session(
        &self,
        adapter: &dyn Adapter,
        from: &str,
        env: &BTreeMap<String, String>,
        cwd: &str,
        session_ref: &str,
    ) {
        // Claude names the project after the directory as the OS reports it.
        let real = fs::canonicalize(cwd)
            .map_or_else(|_| cwd.to_owned(), |p| p.to_string_lossy().into_owned());
        let Some(log) = adapter
            .session_log_paths(env, &real, session_ref)
            .into_iter()
            .next()
        else {
            return;
        };
        let runs_dir = self.opts.runs_dir.clone();
        let earlier = self.sup.run_dir(from);
        let user_home = env.get("HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
        let done = tokio::task::spawn_blocking(move || {
            let mut dirs = other_dirs(&runs_dir, user_home.as_deref());
            dirs.extend(named_by_run(&earlier));
            bring(&log, &dirs)
        })
        .await
        .map_err(io::Error::other)
        .and_then(|r| r);
        match done {
            Ok(None) => {}
            Ok(Some(from)) => tracing::warn!(
                session_ref,
                from = %from.display(),
                "the session was in another Claude config directory; copied"
            ),
            Err(e) => tracing::warn!(session_ref, error = %e, "could not copy a session"),
        }
    }

    /// The brief of a new session in place of `run`'s, which could not be opened: with where its
    /// conversation is, and `true`, when that is still there.
    pub(super) fn with_earlier_talk(&self, run: &Run, brief: &str) -> (String, bool) {
        let real = fs::canonicalize(&run.cwd)
            .map_or_else(|_| run.cwd.clone(), |p| p.to_string_lossy().into_owned());
        let log = self
            .adapters
            .get(&run.adapter)
            .zip(run.session_ref.as_deref())
            .into_iter()
            .flat_map(|(a, s)| a.session_log_paths(&self.opts.host_env, &real, s))
            .find(|p| p.is_file());
        log.map_or_else(|| (brief.to_owned(), false), |p| {
            (format!(
                "{brief}\n\n## Read this first\n\nAn earlier session worked on this task and could not be opened again, so you are a new one. Its conversation is in {}: JSON lines, the newest last. Read the end of it, and the git log and files in this directory, before you go on; do not start over.",
                p.display()
            ), true)
        })
    }

    /// Remembers a config directory other than the default one, for a daemon that is not told.
    pub(super) fn note_config_dir(&self, env: &BTreeMap<String, String>) {
        let Some(dir) = env.get(CONFIG_DIR).filter(|d| !d.is_empty()) else {
            return;
        };
        let mut dirs = known(&self.opts.runs_dir);
        if dirs.insert(PathBuf::from(dir))
            && let Err(e) = private_dir(&self.opts.runs_dir)
                .map_err(io::Error::other)
                .and_then(|()| serde_json::to_vec(&dirs).map_err(io::Error::other))
                .and_then(|b| fs::write(self.opts.runs_dir.join(KNOWN), b))
        {
            tracing::warn!(error = %e, "could not note Claude's config directory");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn put(path: &Path, text: &str, age_s: u64) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        let at = SystemTime::now() - Duration::from_secs(age_s);
        fs::File::options()
            .append(true)
            .open(path)
            .unwrap()
            .set_modified(at)
            .unwrap();
    }

    #[test]
    fn a_session_kept_elsewhere_is_copied_with_what_lies_beside_it() {
        let d = tempfile::tempdir().unwrap();
        let old = d.path().join(".claude-work");
        // Under another project: the agent had entered a worktree of its own.
        put(&old.join("projects/-w--x/s1.jsonl"), "talk", 60);
        put(&old.join("projects/-w--x/s1/subagents/a.jsonl"), "sub", 60);
        let log = d.path().join(".claude/projects/-w/s1.jsonl");
        let dirs = other_dirs(&d.path().join("runs"), Some(d.path()));
        assert!(bring(&log, &dirs).unwrap().is_some());
        assert_eq!(fs::read_to_string(&log).unwrap(), "talk");
        let sub = log.with_extension("").join("subagents/a.jsonl");
        assert_eq!(fs::read_to_string(sub).unwrap(), "sub");
        // Found from now on, so nothing more to do.
        assert!(bring(&log, &dirs).unwrap().is_none());
    }

    #[test]
    fn the_longer_and_later_copy_wins() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        let (in_a, in_b) = (a.join("projects/-w/s.jsonl"), b.join("projects/-w/s.jsonl"));
        let dirs = BTreeSet::from([a, b]);
        put(&in_a, "one", 60);
        put(&in_b, "one two", 10);
        // Back in `a`: what was said in `b` comes along, and `b` never gets the older one.
        assert!(bring(&in_b, &dirs).unwrap().is_none());
        assert_eq!(bring(&in_a, &dirs).unwrap(), Some(in_b));
        assert_eq!(fs::read_to_string(&in_a).unwrap(), "one two");
    }

    #[test]
    fn a_run_of_an_older_daemon_names_its_directory() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("odd");
        fs::create_dir_all(dir.join("projects")).unwrap();
        let v = serde_json::json!({"sandbox": {"deny": ["/nowhere", dir, "x"]}});
        fs::write(d.path().join("claude-settings.json"), v.to_string()).unwrap();
        assert_eq!(named_by_run(d.path()), BTreeSet::from([dir]));
    }

    #[test]
    fn no_session_anywhere_changes_nothing() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("c/projects/-w/s.jsonl");
        let dirs = other_dirs(&d.path().join("runs"), Some(d.path()));
        assert!(bring(&log, &dirs).unwrap().is_none());
        assert!(!log.exists());
    }
}
