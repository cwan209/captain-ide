//! `capi self-update` (§7.8 更新): get the release tarball, check its signature against the key
//! built into this binary, then hand the checked tarball to the install.sh it carries, so an update
//! and a fresh install run the same steps (unpack, codesign, switch `current`, re-register launchd).
//!
//! Not yet the §7.6 drain: the daemon has no draining mode, so an update with live runs is refused
//! unless `--force`; the restarted daemon then recovers them the way it does after a crash (§7.5).

use std::path::{Path, PathBuf};
use std::process::Command;

use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;

use super::Env;
use super::launchd::{label_for, plist_path};
use super::layout::{
    CLI_NAME, InstallLayout, REPO, asset_name, install_layout, installed_build, refuse_for_agents,
    release_pubkey, verify_tarball,
};

pub const SELF_UPDATE_USAGE: &str =
    "capi self-update [--from <tarball>] [--version <tag>] [--force] [--dry-run]";

/// What install.sh reads besides `CAPTAIN_HOME`: where to put the shim, the workspace and daemon
/// settings to keep, and the test-mode switches the black-box install case uses.
const PASSED_TO_INSTALL: [&str; 9] = [
    "HOME",
    "PATH",
    "CAPTAIN_WORKSPACE",
    "CAPTAIN_WEB_PORT",
    "CAPTAIN_DEFAULT_MODEL",
    "CAPTAIN_CAPTAIN_MODEL",
    "CAPTAIN_INSTALL_TEST",
    "CAPTAIN_INSTALL_TEST_PUBKEY",
    "CAPTAIN_INSTALL_TEST_NODE",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Opts {
    pub from: Option<PathBuf>,
    pub version: Option<String>,
    pub force: bool,
}

fn usage(msg: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Usage, msg).with_hint(SELF_UPDATE_USAGE)
}

pub fn parse(args: &[String]) -> Result<Opts, CaptainError> {
    let mut o = Opts::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--from" => {
                o.from = Some(PathBuf::from(
                    it.next().ok_or_else(|| usage("--from needs a value"))?,
                ));
            }
            "--version" => {
                o.version = Some(
                    it.next()
                        .ok_or_else(|| usage("--version needs a value"))?
                        .clone(),
                );
            }
            "--force" => o.force = true,
            other => return Err(usage(format!("unknown option {other}"))),
        }
    }
    Ok(o)
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct Release {
    pub tag_name: String,
    pub draft: bool,
    pub prerelease: bool,
}

/// Newest stable release, else the newest prerelease; install.sh uses the same rule.
#[must_use]
pub fn pick_release(list: &[Release]) -> Option<&str> {
    let published: Vec<&Release> = list.iter().filter(|r| !r.draft).collect();
    published
        .iter()
        .find(|r| !r.prerelease)
        .or_else(|| published.first())
        .map(|r| r.tag_name.as_str())
}

/// Network access self-update needs; tests stand in for it.
pub trait Fetch {
    fn get(&self, url: &str) -> Result<Vec<u8>, String>;
}

#[derive(Debug)]
pub struct Https;

impl Fetch for Https {
    fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        let mut res = ureq::get(url)
            .header("accept", "application/vnd.github+json")
            .header("user-agent", "captain-self-update")
            .call()
            .map_err(|e| format!("{url}: {e}"))?;
        res.body_mut()
            .with_config()
            .limit(512 * 1024 * 1024)
            .read_to_vec()
            .map_err(|e| format!("{url}: {e}"))
    }
}

/// GitHub's `releases/latest` skips prereleases, and every release so far is one, so list.
pub fn latest_tag(fetch: &dyn Fetch) -> Result<String, CaptainError> {
    let body = fetch
        .get(&format!(
            "https://api.github.com/repos/{REPO}/releases?per_page=20"
        ))
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("listing releases: {e}")))?;
    let list: Vec<Release> = serde_json::from_slice(&body)
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("listing releases: {e}")))?;
    pick_release(&list)
        .map(str::to_owned)
        .ok_or_else(|| CaptainError::new(ErrorCode::NotFound, format!("{REPO} has no releases")))
}

/// Keep the build `current` points at and the one before it; drop older ones.
pub fn prune(layout: &InstallLayout, previous: &Path) -> Vec<String> {
    let Ok(cur) = std::fs::read_link(&layout.current) else {
        return Vec::new();
    };
    let keep = [layout.daemon_dir.join(cur), previous.to_path_buf()];
    let mut removed = Vec::new();
    let Ok(entries) = std::fs::read_dir(&layout.daemon_dir) else {
        return removed;
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    for name in names {
        let dir = layout.daemon_dir.join(&name);
        if name == "current"
            || name.starts_with("current.")
            || keep.contains(&dir)
            || !dir.join("BUILD_HASH").exists()
        {
            continue;
        }
        if std::fs::remove_dir_all(&dir).is_ok() {
            removed.push(name);
        }
    }
    removed
}

/// What the update would do, or did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    AlreadyCurrent(String),
    DryRun {
        from: String,
        to: String,
    },
    Updated {
        from: String,
        to: String,
        previous: PathBuf,
        pruned: Vec<String>,
    },
}

/// Everything outside the file system that an update touches.
pub struct Deps<'a> {
    pub env: &'a Env,
    pub fetch: &'a dyn Fetch,
    /// Live runs on the daemon this install runs, 0 when none answers.
    pub live_runs: &'a dyn Fn() -> usize,
    pub macos: bool,
    pub dry_run: bool,
    pub say: &'a mut dyn FnMut(&str),
}

impl std::fmt::Debug for Deps<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Deps")
            .field("macos", &self.macos)
            .field("dry_run", &self.dry_run)
            .finish_non_exhaustive()
    }
}

fn internal(msg: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Internal, msg)
}

fn io_err(what: &Path, e: &std::io::Error) -> CaptainError {
    internal(format!("{}: {e}", what.display()))
}

pub fn run(opts: &Opts, d: &mut Deps<'_>) -> Result<Outcome, CaptainError> {
    refuse_for_agents(d.env, "self-update")?;
    let layout = install_layout(d.env);
    let Some(installed) = installed_build(&layout) else {
        return Err(CaptainError::new(
            ErrorCode::Usage,
            format!(
                "no installed Captain under {} (this {CLI_NAME} runs from a checkout)",
                layout.home.display()
            ),
        )
        .with_hint(
            "in a checkout, update with git pull and a build; install a release with install.sh",
        ));
    };
    let work = layout.home.join(format!(".update.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| io_err(&work, &e))?;
    let out = update_in(&work, opts, &layout, &installed, d);
    let _ = std::fs::remove_dir_all(&work);
    out
}

#[allow(clippy::too_many_lines)] // one sequence of steps, in the order install.sh expects
fn update_in(
    work: &Path,
    opts: &Opts,
    layout: &InstallLayout,
    installed: &super::layout::InstalledBuild,
    d: &mut Deps<'_>,
) -> Result<Outcome, CaptainError> {
    let tarball = work.join("captain.tar.gz");
    // The OpenSSH form of the same signature: a v2 install.sh checks it with `ssh-keygen -Y
    // verify` (no Node there). Releases before it have none; their install.sh does not ask.
    let (bytes, sig, sshsig, label) = if let Some(from) = &opts.from {
        let from = std::path::absolute(from).unwrap_or_else(|_| from.clone());
        let sig_path = PathBuf::from(format!("{}.sig", from.display()));
        if !sig_path.exists() {
            return Err(CaptainError::new(
                ErrorCode::Usage,
                format!(
                    "{} not found: the signature must sit next to it",
                    sig_path.display()
                ),
            ));
        }
        let sshsig_path = PathBuf::from(format!("{}.sshsig", from.display()));
        (
            std::fs::read(&from).map_err(|e| io_err(&from, &e))?,
            std::fs::read_to_string(&sig_path).map_err(|e| io_err(&sig_path, &e))?,
            std::fs::read(&sshsig_path).ok(),
            from.display().to_string(),
        )
    } else {
        let tag = match &opts.version {
            Some(v) => v.clone(),
            None => latest_tag(d.fetch)?,
        };
        let asset = asset_name();
        let base = format!("https://github.com/{REPO}/releases/download/{tag}");
        (d.say)(&format!("downloading {asset} from release {tag}"));
        let bytes = d.fetch.get(&format!("{base}/{asset}")).map_err(internal)?;
        let sig = d
            .fetch
            .get(&format!("{base}/{asset}.sig"))
            .map_err(internal)?;
        let sshsig = d.fetch.get(&format!("{base}/{asset}.sshsig")).ok();
        (
            bytes,
            String::from_utf8_lossy(&sig).into_owned(),
            sshsig,
            format!("{REPO}@{tag}"),
        )
    };
    // Check before unpacking anything.
    if !verify_tarball(&bytes, &sig, &release_pubkey(d.env)) {
        return Err(CaptainError::new(
            ErrorCode::Validation,
            format!("signature check FAILED for {label}: not installing it"),
        )
        .with_hint("the tarball was changed or signed with another key"));
    }
    (d.say)("signature OK");
    std::fs::write(&tarball, &bytes).map_err(|e| io_err(&tarball, &e))?;
    let sig_out = work.join("captain.tar.gz.sig");
    std::fs::write(&sig_out, sig.as_bytes()).map_err(|e| io_err(&sig_out, &e))?;
    if let Some(sshsig) = &sshsig {
        let out = work.join("captain.tar.gz.sshsig");
        std::fs::write(&out, sshsig).map_err(|e| io_err(&out, &e))?;
    }

    let unpack = work.join("unpack");
    std::fs::create_dir_all(&unpack).map_err(|e| io_err(&unpack, &e))?;
    let st = Command::new("tar")
        .arg("-xzf")
        .arg(&tarball)
        .arg("-C")
        .arg(&unpack)
        .status()
        .map_err(|e| internal(format!("tar: {e}")))?;
    if !st.success() {
        return Err(CaptainError::new(
            ErrorCode::Validation,
            "could not unpack the tarball",
        ));
    }
    let top = std::fs::read_dir(&unpack)
        .map_err(|e| io_err(&unpack, &e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("captain-"))
        })
        .ok_or_else(|| CaptainError::new(ErrorCode::Validation, "unexpected tarball layout"))?;
    let new_hash = std::fs::read_to_string(top.join("BUILD_HASH"))
        .map_err(|_| CaptainError::new(ErrorCode::Validation, "the tarball has no BUILD_HASH"))?
        .trim()
        .to_owned();
    let script = top.join("install.sh");
    if !script.exists() {
        return Err(CaptainError::new(
            ErrorCode::Validation,
            format!("build {new_hash} predates self-update (it carries no install.sh)"),
        )
        .with_hint("install it once with: sh install.sh --from <tarball>"));
    }
    if new_hash == installed.hash && !opts.force {
        (d.say)(&format!("already on build {new_hash}"));
        return Ok(Outcome::AlreadyCurrent(new_hash));
    }
    (d.say)(&format!("build {} → {new_hash}", installed.hash));

    let live = (d.live_runs)();
    if live > 0 && !opts.force {
        return Err(CaptainError::new(
            ErrorCode::Conflict,
            format!("{live} run(s) are live; updating restarts the daemon and interrupts them"),
        )
        .with_hint(
            "wait until they finish, or repeat with --force (they are resumed after the restart)",
        ));
    }
    if d.dry_run {
        (d.say)(&format!(
            "dry run: would install {new_hash} and restart the daemon"
        ));
        return Ok(Outcome::DryRun {
            from: installed.hash.clone(),
            to: new_hash,
        });
    }

    // Re-register launchd only where it is registered now; otherwise just switch the files.
    let launchd = d.macos && plist_path(d.env, &label_for(&layout.home)).exists();
    let mut cmd = Command::new("sh");
    cmd.arg(&script).arg("--from").arg(&tarball);
    if !launchd {
        cmd.arg("--no-launchd");
    }
    // The environment this capi was given (tests build their own), not just the process's.
    for key in PASSED_TO_INSTALL {
        if let Some(v) = d.env.get(key) {
            cmd.env(key, v);
        }
    }
    cmd.env("CAPTAIN_HOME", &layout.home);
    let o = cmd
        .output()
        .map_err(|e| internal(format!("install.sh: {e}")))?;
    let stdout = String::from_utf8_lossy(&o.stdout);
    for line in stdout.lines() {
        (d.say)(line);
    }
    if !o.status.success() {
        return Err(internal(format!(
            "install.sh failed: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        ))
        .with_hint(format!(
            "the previous build is still in {}",
            installed.dir.display()
        )));
    }
    let pruned = prune(layout, &installed.dir);
    if !pruned.is_empty() {
        (d.say)(&format!("removed old builds: {}", pruned.join(", ")));
    }
    (d.say)(&format!(
        "updated to {new_hash}; the previous build stays in {} for a rollback",
        installed.dir.display()
    ));
    Ok(Outcome::Updated {
        from: installed.hash.clone(),
        to: new_hash,
        previous: installed.dir.clone(),
        pruned,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(tag: &str, draft: bool, pre: bool) -> Release {
        Release {
            tag_name: tag.into(),
            draft,
            prerelease: pre,
        }
    }

    #[test]
    fn stable_first_else_newest_prerelease() {
        assert_eq!(
            pick_release(&[
                rel("v3", true, false),
                rel("v2-pre", false, true),
                rel("v1", false, false)
            ]),
            Some("v1")
        );
        assert_eq!(
            pick_release(&[rel("p2", false, true), rel("p1", false, true)]),
            Some("p2")
        );
        assert_eq!(pick_release(&[rel("d", true, true)]), None);
    }

    #[test]
    fn options() {
        let o = parse(&["--from".into(), "/t.tgz".into(), "--force".into()]).unwrap();
        assert_eq!(o.from, Some(PathBuf::from("/t.tgz")));
        assert!(o.force);
        assert_eq!(
            parse(&["--version".into()]).unwrap_err().code(),
            ErrorCode::Usage
        );
        assert_eq!(
            parse(&["--nope".into()]).unwrap_err().code(),
            ErrorCode::Usage
        );
    }

    #[test]
    fn prune_keeps_current_and_previous() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().display().to_string();
        let env = Env::from_pairs([("HOME", "/u"), ("CAPTAIN_HOME", home.as_str())]);
        let l = install_layout(&env);
        for h in ["a", "b", "c"] {
            std::fs::create_dir_all(l.daemon_dir.join(h)).unwrap();
            std::fs::write(l.daemon_dir.join(h).join("BUILD_HASH"), h).unwrap();
        }
        std::fs::create_dir_all(l.daemon_dir.join("notabuild")).unwrap();
        std::os::unix::fs::symlink("c", &l.current).unwrap();
        assert_eq!(prune(&l, &l.daemon_dir.join("b")), vec!["a".to_owned()]);
        assert!(l.daemon_dir.join("notabuild").exists());
    }

    struct Releases(std::collections::HashMap<String, Vec<u8>>);
    impl Fetch for Releases {
        fn get(&self, url: &str) -> Result<Vec<u8>, String> {
            self.0.get(url).cloned().ok_or_else(|| format!("404 {url}"))
        }
    }

    /// A v2 install.sh verifies `<tarball>.sshsig` with ssh-keygen: the update must hand it over.
    #[test]
    fn hands_both_signatures_to_install_sh() {
        use base64::Engine as _;
        use base64::engine::general_purpose::STANDARD;
        use ed25519_dalek::{Signer, SigningKey};
        let d = tempfile::tempdir().unwrap();
        let home = d.path().join("home");
        let env_home = home.display().to_string();
        // A signed release whose install.sh lists what sits next to the tarball it was given.
        let src = d.path().join("src/captain-new");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("BUILD_HASH"), "new\n").unwrap();
        std::fs::write(
            src.join("install.sh"),
            "ls \"$(dirname \"$2\")\" > \"$CAPTAIN_HOME/seen\"\n",
        )
        .unwrap();
        let tgz = d.path().join("r.tgz");
        let ok = Command::new("tar")
            .arg("-czf")
            .arg(&tgz)
            .arg("-C")
            .arg(d.path().join("src"))
            .arg("captain-new")
            .status()
            .unwrap();
        assert!(ok.success());
        let bytes = std::fs::read(&tgz).unwrap();
        let sk = SigningKey::from_bytes(&[9u8; 32]);
        let mut der = super::super::layout::ED25519_SPKI_PREFIX.to_vec();
        der.extend_from_slice(sk.verifying_key().as_bytes());
        let pubkey = STANDARD.encode(der);
        let sig = STANDARD.encode(sk.sign(&bytes).to_bytes());
        let base = format!("https://github.com/{REPO}/releases/download/v9");
        let asset = asset_name();
        let fetch = Releases(
            [
                (format!("{base}/{asset}"), bytes),
                (format!("{base}/{asset}.sig"), sig.into_bytes()),
                (format!("{base}/{asset}.sshsig"), b"SSHSIG".to_vec()),
            ]
            .into_iter()
            .collect(),
        );
        let env = Env::from_pairs([
            ("HOME", d.path().to_str().unwrap()),
            ("CAPTAIN_HOME", env_home.as_str()),
            ("CAPTAIN_INSTALL_TEST", "1"),
            ("CAPTAIN_INSTALL_TEST_PUBKEY", pubkey.as_str()),
        ]);
        let l = install_layout(&env);
        std::fs::create_dir_all(l.daemon_dir.join("old")).unwrap();
        std::fs::write(l.daemon_dir.join("old/BUILD_HASH"), "old").unwrap();
        std::os::unix::fs::symlink("old", &l.current).unwrap();
        let opts = parse(&["--version".into(), "v9".into()]).unwrap();
        let mut said = Vec::new();
        let mut say = |s: &str| said.push(s.to_owned());
        let mut deps = Deps {
            env: &env,
            fetch: &fetch,
            live_runs: &|| 0,
            macos: false,
            dry_run: false,
            say: &mut say,
        };
        let out = run(&opts, &mut deps).unwrap();
        assert!(matches!(out, Outcome::Updated { .. }), "{out:?}");
        let seen = std::fs::read_to_string(home.join("seen")).unwrap();
        let names: Vec<&str> = seen.lines().collect();
        assert!(names.contains(&"captain.tar.gz.sig"), "{names:?}");
        assert!(names.contains(&"captain.tar.gz.sshsig"), "{names:?}");
    }
}
