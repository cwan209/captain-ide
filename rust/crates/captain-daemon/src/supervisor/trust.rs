//! Claude Code's workspace trust (M0 spike §8, TECH_DESIGN §8.2), ported from runs/trust.ts.
//! Reading: has the person accepted the trust dialog for a directory? Writing (Luke 12/14): only
//! for directories Captain created itself (its worktrees), with a backup first and a careful
//! write, because Claude rewrites `~/.claude.json` itself. Like Claude Code, the file lives in
//! `$CLAUDE_CONFIG_DIR` when that is set: a test install points it at a throwaway directory so its
//! trust entries never reach the person's own file.

use std::path::{Component, Path, PathBuf};

use rand::RngCore as _;
use serde_json::{Map, Value};

use crate::BoxFuture;
use crate::supervisor::TrustGate;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustState {
    Trusted,
    Untrusted,
    /// The file is missing or not shaped as expected: the screen probe is the safety net.
    Unknown,
}

const FILE: &str = ".claude.json";
const BACKUP_PREFIX: &str = "claude.json.";
const KEEP_BACKUPS: usize = 20;

fn projects_of(config: &Value) -> Option<&Map<String, Value>> {
    config.get("projects")?.as_object()
}

fn is_accepted(entry: Option<&Value>) -> bool {
    entry.and_then(|e| e.get("hasTrustDialogAccepted")) == Some(&Value::Bool(true))
}

/// The path as given and, last, its realpath (what Claude records).
fn candidates(dir: &str) -> Vec<String> {
    let mut out = vec![dir.to_owned()];
    if let Ok(real) = std::fs::canonicalize(dir) {
        let real = real.to_string_lossy().into_owned();
        if real != dir {
            out.push(real);
        }
    }
    out
}

/// [`candidates`] for a directory that may not exist yet: its realpath is then the parent's
/// realpath plus its name, which is what Claude will record.
fn trust_keys(dir: &str) -> Vec<String> {
    let mut out = candidates(dir);
    if out.len() > 1 || std::fs::symlink_metadata(dir).is_ok() {
        return out;
    }
    let p = Path::new(dir);
    if let (Some(parent), Some(name)) = (p.parent(), p.file_name())
        && let Ok(real_parent) = std::fs::canonicalize(parent)
    {
        let real = real_parent.join(name).to_string_lossy().into_owned();
        if real != dir {
            out.push(real);
        }
    }
    out
}

/// The directory holding Claude Code's `.claude.json`, as Claude Code picks it:
/// `$CLAUDE_CONFIG_DIR` when set and not empty, else `$HOME`. `None` with neither.
#[must_use]
pub fn claude_config_home<'a>(var: impl Fn(&str) -> Option<&'a str>) -> Option<PathBuf> {
    let set = |k: &str| var(k).filter(|v| !v.is_empty());
    set("CLAUDE_CONFIG_DIR")
        .or_else(|| set("HOME"))
        .map(PathBuf::from)
}

/// Has the person accepted Claude's workspace trust dialog for `dir`? `home` is
/// [`claude_config_home`].
#[must_use]
pub fn claude_trust(dir: &str, home: &Path) -> TrustState {
    let Some(config) = std::fs::read(home.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    else {
        return TrustState::Unknown;
    };
    let Some(projects) = projects_of(&config) else {
        return TrustState::Unknown;
    };
    if candidates(dir).iter().any(|p| is_accepted(projects.get(p))) {
        TrustState::Trusted
    } else {
        TrustState::Untrusted
    }
}

/// Is `dir` one Captain made itself (strictly under `owned_root`)?
#[must_use]
pub fn is_captain_owned(dir: &Path, owned_root: &Path) -> bool {
    dir.strip_prefix(owned_root).is_ok_and(|rel| {
        rel.components().next().is_some()
            && rel.components().all(|c| matches!(c, Component::Normal(_)))
    })
}

/// The directories Captain made itself, whose trust it may write (Luke 12/14): anything under its
/// worktrees root, and the folders it makes directly in `<workspace>/Artifacts` for trees without
/// a repository (#252, #342). Artifacts itself and anything deeper are the person's.
#[derive(Debug, Clone, Default)]
pub struct OwnedDirs {
    pub worktrees: PathBuf,
    pub artifacts: Option<PathBuf>,
}

impl OwnedDirs {
    #[must_use]
    pub fn contains(&self, dir: &Path) -> bool {
        is_captain_owned(dir, &self.worktrees)
            || self.artifacts.as_deref().is_some_and(|a| {
                is_captain_owned(dir, a)
                    && dir
                        .strip_prefix(a)
                        .is_ok_and(|r| r.components().count() == 1)
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrantResult {
    /// `backup` is `None` when nothing needed writing.
    Granted {
        backup: Option<PathBuf>,
    },
    Refused {
        reason: String,
    },
}

#[derive(Debug, Clone)]
pub struct GrantOptions {
    /// Where Claude keeps `.claude.json`: [`claude_config_home`].
    pub home: PathBuf,
    /// Where the copy taken before each write goes (`~/.captain/backups`).
    pub backup_dir: PathBuf,
}

/// Record trust for directories Captain created. The caller decides whether each is Captain's
/// own; this only writes. Several dirs go in one write: every write races Claude's own.
pub fn grant_claude_trust(dirs: &[String], opts: &GrantOptions) -> GrantResult {
    let wanted: Vec<Vec<String>> = dirs.iter().map(|d| trust_keys(d)).collect();
    let mut written = Vec::new();
    let r = edit_claude_config(opts, |projects| {
        written.clear();
        let mut next: Option<Map<String, Value>> = None;
        for keys in &wanted {
            if keys.iter().any(|k| is_accepted(projects.get(k))) {
                continue;
            }
            // Claude keys projects by the resolved working directory.
            let Some(key) = keys.last() else { continue };
            let n = next.get_or_insert_with(|| projects.clone());
            let mut entry = projects
                .get(key)
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            entry.insert("hasTrustDialogAccepted".into(), Value::Bool(true));
            n.insert(key.clone(), Value::Object(entry));
            written.push(key.clone());
        }
        next
    });
    if let GrantResult::Granted { backup: Some(b) } = &r {
        tracing::info!(dirs = ?written, backup = %b.display(), "workspace trust written to ~/.claude.json");
    }
    r
}

/// Drop Claude's entry for a worktree Captain removed, so trust does not outlive the directory.
pub fn revoke_claude_trust(dir: &str, opts: &GrantOptions) -> GrantResult {
    let mut keys = vec![dir.to_owned()];
    let p = Path::new(dir);
    if let (Some(parent), Some(name)) = (p.parent(), p.file_name())
        && let Ok(real_parent) = std::fs::canonicalize(parent)
    {
        let real = real_parent.join(name).to_string_lossy().into_owned();
        if !keys.contains(&real) {
            keys.push(real);
        }
    }
    let r = edit_claude_config(opts, |projects| {
        if !keys.iter().any(|k| projects.contains_key(k)) {
            return None;
        }
        Some(
            projects
                .iter()
                .filter(|(k, _)| !keys.contains(k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        )
    });
    if let GrantResult::Granted { backup: Some(b) } = &r {
        tracing::info!(dir, backup = %b.display(), "workspace trust removed from ~/.claude.json");
    }
    r
}

/// A worktree is gone (§5.9): drop its trust, but only for a directory Captain made, like the
/// grant. Anything else, or no home to write in, is left alone. Wired as the worktrees'
/// `on_removed`, so archive, delete, orphan cleanup and trial cleanup all go through it.
#[must_use]
pub fn trust_revoker(
    home: Option<PathBuf>,
    owned_root: PathBuf,
    backup_dir: PathBuf,
) -> Option<crate::domains::git::worktrees::OnRemoved> {
    let home = home.filter(|h| !h.as_os_str().is_empty())?;
    let opts = GrantOptions { home, backup_dir };
    Some(std::sync::Arc::new(move |dir: PathBuf| {
        let opts = opts.clone();
        let root = owned_root.clone();
        Box::pin(async move {
            if !is_captain_owned(&dir, &root) {
                return;
            }
            let shown = dir.to_string_lossy().into_owned();
            let r = tokio::task::spawn_blocking(move || revoke_claude_trust(&shown, &opts)).await;
            if let Ok(GrantResult::Refused { reason }) = r {
                tracing::warn!(dir = %dir.display(), reason, "workspace trust not removed");
            }
        })
    }))
}

fn refused(reason: String) -> GrantResult {
    GrantResult::Refused { reason }
}

/// Read `~/.claude.json`, let `edit` return new `projects` (or `None`: nothing to do), write it
/// back. Never creates the file, never writes through a symlink, keeps every other key; backs it
/// up first; writes a temp file and renames it over after checking the file did not change since
/// it was read (else starts over, up to three times).
fn edit_claude_config(
    opts: &GrantOptions,
    mut edit: impl FnMut(&Map<String, Value>) -> Option<Map<String, Value>>,
) -> GrantResult {
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    let path = opts.home.join(FILE);
    let shown = path.display();
    for _ in 0..3 {
        let Ok(st) = std::fs::symlink_metadata(&path) else {
            return refused(format!(
                "{shown} does not exist (Claude Code has never run)"
            ));
        };
        if !st.file_type().is_file() {
            return refused(format!(
                "{shown} is not a regular file; not writing through it"
            ));
        }
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return refused(format!("{shown} could not be read"));
        };
        let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(&raw) else {
            return refused(format!("{shown} is not a JSON object"));
        };
        let empty = Map::new();
        let projects = match obj.get("projects") {
            None => &empty,
            Some(Value::Object(p)) => p,
            Some(_) => return refused(format!("{shown}: \"projects\" is not an object")),
        };
        let Some(projects) = edit(projects) else {
            return GrantResult::Granted { backup: None };
        };
        obj.insert("projects".into(), Value::Object(projects));

        let backup = match write_backup(&raw, &opts.backup_dir) {
            Ok(b) => b,
            Err(e) => return refused(format!("backup failed: {e}")),
        };
        let mut suffix = [0u8; 6];
        rand::rng().fill_bytes(&mut suffix);
        let hex = hex(&suffix);
        let tmp = path.with_file_name(format!("{FILE}.captain-{hex}.tmp"));
        let Ok(mut body) = serde_json::to_string_pretty(&Value::Object(obj)) else {
            return refused("could not encode the new config".into());
        };
        body.push('\n');
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(st.permissions().mode() & 0o777)
            .open(&tmp)
            .and_then(|mut f| std::io::Write::write_all(&mut f, body.as_bytes()));
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return refused(format!("write {}: {e}", tmp.display()));
        }
        if std::fs::read_to_string(&path).ok().as_deref() != Some(raw.as_str()) {
            // Claude wrote in between: start over from its version.
            let _ = std::fs::remove_file(&tmp);
            continue;
        }
        if let Err(e) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return refused(format!("rename over {shown}: {e}"));
        }
        return GrantResult::Granted {
            backup: Some(backup),
        };
    }
    refused(format!(
        "{shown} kept changing while Captain tried to update it"
    ))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn write_backup(raw: &str, dir: &Path) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let stamp =
        crate::clock::iso_from_ms(crate::clock::Clock::system().now_ms()).replace([':', '.'], "-");
    let mut r = [0u8; 3];
    rand::rng().fill_bytes(&mut r);
    let hex = hex(&r);
    let file = dir.join(format!("{BACKUP_PREFIX}{stamp}-{hex}"));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&file)?;
    std::io::Write::write_all(&mut f, raw.as_bytes())?;
    let mut all: Vec<String> = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(BACKUP_PREFIX))
        .collect();
    all.sort();
    let excess = all.len().saturating_sub(KEEP_BACKUPS);
    for old in all.iter().take(excess) {
        let _ = std::fs::remove_file(dir.join(old));
    }
    Ok(file)
}

/// The supervisor's trust check: a definite "untrusted" blocks, unless the directory is
/// Captain's own and trusting it worked.
#[derive(Debug, Clone)]
pub struct ClaudeTrustGate {
    pub grant: GrantOptions,
    /// Only these may be trusted for the person.
    pub owned: OwnedDirs,
}

impl TrustGate for ClaudeTrustGate {
    fn blocked<'a>(&'a self, dir: &'a str) -> BoxFuture<'a, bool> {
        let this = self.clone();
        let dir = dir.to_owned();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                if claude_trust(&dir, &this.grant.home) != TrustState::Untrusted {
                    return false;
                }
                if !this.owned.contains(Path::new(&dir)) {
                    return true;
                }
                matches!(
                    grant_claude_trust(std::slice::from_ref(&dir), &this.grant),
                    GrantResult::Refused { .. }
                ) || claude_trust(&dir, &this.grant.home) == TrustState::Untrusted
            })
            .await
            .unwrap_or(true)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn config_home_is_claude_config_dir_else_home() {
        fn env(
            pairs: &'static [(&'static str, &'static str)],
        ) -> impl Fn(&str) -> Option<&'static str> {
            move |k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| *v)
        }
        let both = env(&[("HOME", "/h"), ("CLAUDE_CONFIG_DIR", "/c")]);
        assert_eq!(claude_config_home(both), Some(PathBuf::from("/c")));
        let empty = env(&[("HOME", "/h"), ("CLAUDE_CONFIG_DIR", "")]);
        assert_eq!(claude_config_home(empty), Some(PathBuf::from("/h")));
        assert_eq!(claude_config_home(env(&[])), None);
    }

    fn setup(config: &Value) -> (tempfile::TempDir, GrantOptions) {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(FILE), serde_json::to_string(config).unwrap()).unwrap();
        let opts = GrantOptions {
            home,
            backup_dir: dir.path().join("backups"),
        };
        (dir, opts)
    }

    #[test]
    fn reads_trust_and_unknown_shapes() {
        let (dir, opts) =
            setup(&json!({"projects": {"/a": {"hasTrustDialogAccepted": true}, "/b": {}}}));
        assert_eq!(claude_trust("/a", &opts.home), TrustState::Trusted);
        assert_eq!(claude_trust("/b", &opts.home), TrustState::Untrusted);
        assert_eq!(
            claude_trust("/a", &dir.path().join("nohome")),
            TrustState::Unknown
        );
        let (_d, opts) = setup(&json!({"projects": []}));
        assert_eq!(claude_trust("/a", &opts.home), TrustState::Unknown);
    }

    #[test]
    fn grant_keeps_other_keys_backs_up_and_revoke_removes() {
        let cfg = json!({"zeta": 1, "projects": {"/x": {"other": true}}, "alpha": [1, 2]});
        let (dir, opts) = setup(&cfg);
        let wt = dir.path().join("worktrees/t1");
        let wt_s = wt.to_string_lossy().into_owned();
        let r = grant_claude_trust(std::slice::from_ref(&wt_s), &opts);
        let GrantResult::Granted { backup: Some(b) } = r else {
            panic!("{r:?}")
        };
        assert_eq!(
            serde_json::from_str::<Value>(&std::fs::read_to_string(&b).unwrap()).unwrap(),
            cfg
        );
        let raw = std::fs::read_to_string(opts.home.join(FILE)).unwrap();
        let now: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(now["zeta"], 1);
        assert_eq!(now["alpha"], json!([1, 2]));
        assert_eq!(now["projects"]["/x"], json!({"other": true}));
        assert!(
            raw.find("\"zeta\"") < raw.find("\"projects\""),
            "key order kept"
        );
        assert_eq!(claude_trust(&wt_s, &opts.home), TrustState::Trusted);
        // Nothing to do the second time: no write, no backup.
        assert_eq!(
            grant_claude_trust(std::slice::from_ref(&wt_s), &opts),
            GrantResult::Granted { backup: None }
        );
        assert!(matches!(
            revoke_claude_trust(&wt_s, &opts),
            GrantResult::Granted { backup: Some(_) }
        ));
        assert_eq!(claude_trust(&wt_s, &opts.home), TrustState::Untrusted);
    }

    #[tokio::test]
    async fn revoker_drops_only_captains_own_worktrees() {
        let root_dir = tempfile::tempdir().unwrap();
        let root = root_dir.path().join("worktrees");
        std::fs::create_dir_all(&root).unwrap();
        let own = root.join("t1").to_string_lossy().into_owned();
        let (_d, opts) = setup(&json!({"keep": 1, "projects": {
            own.clone(): {"hasTrustDialogAccepted": true},
            "/repos/x": {"hasTrustDialogAccepted": true},
        }}));
        let revoke = trust_revoker(
            Some(opts.home.clone()),
            root.clone(),
            opts.backup_dir.clone(),
        )
        .unwrap();
        revoke(PathBuf::from("/repos/x")).await;
        revoke(PathBuf::from(&own)).await;
        let now: Value =
            serde_json::from_str(&std::fs::read_to_string(opts.home.join(FILE)).unwrap()).unwrap();
        assert_eq!(now["keep"], 1);
        assert!(now["projects"].get(&own).is_none());
        assert_eq!(claude_trust("/repos/x", &opts.home), TrustState::Trusted);
        assert_eq!(std::fs::read_dir(&opts.backup_dir).unwrap().count(), 1);
        // No file: nothing created, nothing fails.
        std::fs::remove_file(opts.home.join(FILE)).unwrap();
        revoke(PathBuf::from(&own)).await;
        assert!(!opts.home.join(FILE).exists());
        assert!(trust_revoker(None, root, opts.backup_dir).is_none());
    }

    #[test]
    fn refuses_symlinks_and_missing_files() {
        let (dir, opts) = setup(&json!({}));
        let real = dir.path().join("real.json");
        std::fs::rename(opts.home.join(FILE), &real).unwrap();
        let none = grant_claude_trust(&["/w".into()], &opts);
        assert!(
            matches!(none, GrantResult::Refused { .. }),
            "never creates the file"
        );
        std::os::unix::fs::symlink(&real, opts.home.join(FILE)).unwrap();
        let link = grant_claude_trust(&["/w".into()], &opts);
        assert!(
            matches!(link, GrantResult::Refused { reason } if reason.contains("not a regular file"))
        );
    }

    #[test]
    fn owned_only_under_the_root() {
        let root = Path::new("/h/.captain/worktrees");
        assert!(is_captain_owned(
            Path::new("/h/.captain/worktrees/t1"),
            root
        ));
        assert!(!is_captain_owned(root, root));
        assert!(!is_captain_owned(
            Path::new("/h/.captain/worktrees/../x"),
            root
        ));
        assert!(!is_captain_owned(Path::new("/h/repos/x"), root));
        let owned = OwnedDirs {
            worktrees: root.to_path_buf(),
            artifacts: Some(PathBuf::from("/ws/Artifacts")),
        };
        assert!(owned.contains(Path::new("/h/.captain/worktrees/t1")));
        assert!(owned.contains(Path::new("/ws/Artifacts/note-1a2b3c4d")));
        assert!(!owned.contains(Path::new("/ws/Artifacts")));
        assert!(!owned.contains(Path::new("/ws/Artifacts/note/deeper")));
        assert!(!owned.contains(Path::new("/ws/Artifacts/..")));
        assert!(!owned.contains(Path::new("/ws")));
    }

    #[tokio::test]
    async fn gate_trusts_own_worktrees_only() {
        let (dir, opts) = setup(&json!({"projects": {}}));
        let gate = ClaudeTrustGate {
            grant: opts.clone(),
            owned: OwnedDirs {
                worktrees: dir.path().join("worktrees"),
                artifacts: Some(dir.path().join("ws/Artifacts")),
            },
        };
        let own = dir
            .path()
            .join("worktrees/t1")
            .to_string_lossy()
            .into_owned();
        assert!(!gate.blocked(&own).await);
        assert_eq!(claude_trust(&own, &opts.home), TrustState::Trusted);
        assert!(gate.blocked("/somewhere/else").await);
        // A no-repo tree's folder in Artifacts is Captain's too (#342).
        let art = dir.path().join("ws/Artifacts/note-1a2b3c4d");
        let art = art.to_string_lossy().into_owned();
        assert!(!gate.blocked(&art).await);
        assert_eq!(claude_trust(&art, &opts.home), TrustState::Trusted);
        // Unknown never blocks: the screen probe decides.
        std::fs::remove_file(opts.home.join(FILE)).unwrap();
        assert!(!gate.blocked("/somewhere/else").await);
    }
}
