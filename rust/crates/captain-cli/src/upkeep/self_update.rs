//! `capi self-update` (§7.8 更新): get the release tarball, check its signature against the key
//! built into this binary, then hand the checked tarball to the install.sh it carries, so an update
//! and a fresh install run the same steps (unpack, codesign, switch `current`, re-register launchd).
//!
//! The signature covers the tarball bytes only, and the tag comes from GitHub's unsigned release
//! list, so a replayed older signed build would pass it. The `VERSION` and `PLATFORM` files inside
//! the signed tarball are what count: an update to an older version than the installed one, or to
//! a tarball that cannot be compared with it, is refused unless `--allow-downgrade`.
//!
//! Not yet the §7.6 drain: the daemon has no draining mode, so an update with live runs is refused
//! unless `--force`; the restarted daemon then recovers them the way it does after a crash (§7.5).

use std::path::{Path, PathBuf};
use std::process::Command;

use captain_protocol::{CaptainError, ErrorCode};
use semver::Version;
use serde::Deserialize;

use super::Env;
use super::launchd::{label_for, plist_path};
use super::layout::{
    CLI_NAME, InstallLayout, PLATFORM_FILE, REPO, VERSION_FILE, asset_name, install_layout,
    installed_build, platform, read_build_file, refuse_for_agents, release_pubkey, verify_tarball,
};

pub const SELF_UPDATE_USAGE: &str = "capi self-update [--from <tarball>] [--version <tag>] [--allow-downgrade] [--force] [--dry-run]";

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
    /// Install a build older than the installed one, or one whose version cannot be compared.
    pub allow_downgrade: bool,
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
            "--allow-downgrade" => o.allow_downgrade = true,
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

/// `v0.2.0-pre.3` → 0.2.0-pre.3. Semver order: 0.2.0-pre.3 < 0.2.0-pre.10 < 0.2.0 < 0.3.0-pre.1.
#[must_use]
pub fn parse_version(tag: &str) -> Option<Version> {
    Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()
}

/// A tag goes into a download URL: the characters install.sh allows, and no `.`/`..` path segment.
pub fn check_tag(tag: &str) -> Result<(), CaptainError> {
    let ok = tag
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        && tag.starts_with(|c: char| c.is_ascii_alphanumeric());
    if ok {
        Ok(())
    } else {
        Err(CaptainError::new(
            ErrorCode::Validation,
            format!("unexpected release tag {tag:?}"),
        )
        .with_hint("a tag is letters, digits, '.', '_' and '-', like v0.2.0"))
    }
}

/// The release to update to, never one older than (or equal to) the installed version.
///
/// - Installed is a prerelease: the newest release above it, stable or not, so a prerelease user
///   is not moved back to the last stable.
/// - Installed is stable, or its version is unknown (a build from before `VERSION`): the newest
///   stable release above it; only when the repository has no stable release at all, the newest
///   prerelease. install.sh, which has nothing installed to compare with, uses this last rule.
///
/// A release counts as a prerelease when GitHub marks it so or its tag says so. Drafts and tags
/// that are not semver are skipped.
#[must_use]
pub fn pick_release<'a>(list: &'a [Release], installed: Option<&Version>) -> Option<&'a str> {
    let published: Vec<(&Release, Version, bool)> = list
        .iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let v = parse_version(&r.tag_name)?;
            let pre = r.prerelease || !v.pre.is_empty();
            Some((r, v, pre))
        })
        .collect();
    let on_prerelease = installed.is_some_and(|i| !i.pre.is_empty());
    let any_stable = published.iter().any(|(_, _, pre)| !pre);
    published
        .iter()
        .filter(|(_, v, pre)| {
            installed.is_none_or(|i| v > i) && (on_prerelease || !any_stable || !pre)
        })
        .max_by(|a, b| a.1.cmp(&b.1))
        .map(|(r, _, _)| r.tag_name.as_str())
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
/// `None`: nothing newer than the installed version.
pub fn latest_tag(
    fetch: &dyn Fetch,
    installed: Option<&Version>,
) -> Result<Option<String>, CaptainError> {
    let body = fetch
        .get(&format!(
            "https://api.github.com/repos/{REPO}/releases?per_page=20"
        ))
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("listing releases: {e}")))?;
    let list: Vec<Release> = serde_json::from_slice(&body)
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("listing releases: {e}")))?;
    match pick_release(&list, installed) {
        Some(tag) => Ok(Some(tag.to_owned())),
        None if installed.is_some() => Ok(None),
        None => Err(CaptainError::new(
            ErrorCode::NotFound,
            format!("{REPO} has no releases"),
        )),
    }
}

/// Whether to go on, given the installed version and the one inside the signed tarball.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    Proceed,
    /// The same version is installed.
    Same,
}

fn downgrade(msg: String) -> CaptainError {
    CaptainError::new(ErrorCode::Conflict, msg).with_hint(
        "repeat with --allow-downgrade to install it anyway (e.g. to roll back on purpose)",
    )
}

/// Refuse an older build, or one that cannot be compared with the installed one, unless
/// `allow_downgrade`. A build without a `VERSION` installed (from before it) compares with nothing,
/// so anything signed may replace it, as before.
pub fn version_gate(
    installed: Option<&str>,
    new: Option<&str>,
    allow_downgrade: bool,
) -> Result<Gate, CaptainError> {
    let Some(installed) = installed else {
        return Ok(Gate::Proceed);
    };
    let Some(iv) = parse_version(installed) else {
        if allow_downgrade {
            return Ok(Gate::Proceed);
        }
        return Err(downgrade(format!(
            "the installed version {installed:?} is not a release version, so the update cannot \
             be checked for a downgrade"
        )));
    };
    let Some(new) = new else {
        if allow_downgrade {
            return Ok(Gate::Proceed);
        }
        return Err(downgrade(format!(
            "the tarball carries no {VERSION_FILE} file, so it cannot be checked against the \
             installed {installed}; it may be an older build"
        )));
    };
    let Some(nv) = parse_version(new) else {
        if allow_downgrade {
            return Ok(Gate::Proceed);
        }
        return Err(downgrade(format!(
            "the tarball's version {new:?} is not a release version, so it cannot be checked \
             against the installed {installed}"
        )));
    };
    match nv.cmp(&iv) {
        std::cmp::Ordering::Less if allow_downgrade => Ok(Gate::Proceed),
        std::cmp::Ordering::Less => Err(downgrade(format!(
            "{new} is older than the installed {installed}: not downgrading"
        ))),
        std::cmp::Ordering::Equal => Ok(Gate::Same),
        std::cmp::Ordering::Greater => Ok(Gate::Proceed),
    }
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
    let installed_version = installed.version.as_deref().and_then(parse_version);
    // The OpenSSH form of the same signature: a v2 install.sh checks it with `ssh-keygen -Y
    // verify` (no Node there). Releases before it have none; their install.sh does not ask.
    let (bytes, sig, sshsig, label, tag) = if let Some(from) = &opts.from {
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
            None,
        )
    } else {
        let tag = if let Some(v) = &opts.version {
            check_tag(v).map_err(|e| e.with_hint(SELF_UPDATE_USAGE))?;
            // Saves the download; the VERSION inside the signed tarball is what decides.
            if let (Some(i), Some(t)) = (&installed_version, parse_version(v))
                && t < *i
                && !opts.allow_downgrade
            {
                return Err(downgrade(format!(
                    "{v} is older than the installed {}: not downgrading",
                    installed.version.as_deref().unwrap_or_default()
                )));
            }
            v.clone()
        } else {
            let Some(tag) = latest_tag(d.fetch, installed_version.as_ref())? else {
                (d.say)(&format!(
                    "already on the newest release ({})",
                    installed.version.as_deref().unwrap_or_default()
                ));
                return Ok(Outcome::AlreadyCurrent(installed.hash.clone()));
            };
            check_tag(&tag)?;
            tag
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
            Some(tag),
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
    let new_version = read_build_file(&top, VERSION_FILE);
    if let Some(built_for) = read_build_file(&top, PLATFORM_FILE)
        && built_for != platform()
    {
        return Err(CaptainError::new(
            ErrorCode::Validation,
            format!(
                "{label} is a build for {built_for}, not for this {}: not installing it",
                platform()
            ),
        )
        .with_hint(format!("use the {} asset", asset_name())));
    }
    // The tag came from the unsigned release list or the command line; the signed file wins.
    if let (Some(tag), Some(v)) = (&tag, &new_version)
        && tag != v
    {
        return Err(CaptainError::new(
            ErrorCode::Validation,
            format!("release {tag} carries a build of {v}: not installing it"),
        )
        .with_hint("the release's assets do not match its tag"));
    }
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
    let gate = version_gate(
        installed.version.as_deref(),
        new_version.as_deref(),
        opts.allow_downgrade,
    )?;
    if gate == Gate::Same && !opts.force {
        (d.say)(&format!(
            "already on {} (build {})",
            new_version.as_deref().unwrap_or_default(),
            installed.hash
        ));
        return Ok(Outcome::AlreadyCurrent(installed.hash.clone()));
    }
    let shown = |v: Option<&str>, h: &str| {
        v.map_or_else(|| format!("build {h}"), |v| format!("{v} (build {h})"))
    };
    (d.say)(&format!(
        "{} → {}",
        shown(installed.version.as_deref(), &installed.hash),
        shown(new_version.as_deref(), &new_hash)
    ));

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

    fn v(s: &str) -> Version {
        parse_version(s).unwrap()
    }

    #[test]
    fn semver_order_with_prereleases() {
        let order = [
            "v0.1.0",
            "v0.2.0-pre.3",
            "v0.2.0-pre.10",
            "v0.2.0",
            "0.2.1",
            "v0.3.0-pre.1",
            "v0.3.0",
            "v1.0.0",
        ];
        for w in order.windows(2) {
            assert!(v(w[0]) < v(w[1]), "{} < {}", w[0], w[1]);
        }
        assert_eq!(v("v0.2.0"), v("0.2.0"));
        assert_eq!(parse_version("v2-pre"), None);
        assert_eq!(parse_version("latest"), None);
    }

    #[test]
    fn without_an_installed_version_stable_first_else_newest_prerelease() {
        assert_eq!(
            pick_release(
                &[
                    rel("v0.3.0", true, false),
                    rel("v0.3.0-pre.1", false, true),
                    rel("v0.2.0", false, false),
                    rel("v0.1.0", false, false),
                ],
                None
            ),
            Some("v0.2.0")
        );
        assert_eq!(
            pick_release(
                &[
                    rel("v0.1.0-pre.2", false, true),
                    rel("v0.1.0-pre.1", false, true)
                ],
                None
            ),
            Some("v0.1.0-pre.2")
        );
        // A release GitHub calls stable whose tag says prerelease is a prerelease.
        assert_eq!(
            pick_release(
                &[
                    rel("v0.3.0-rc.1", false, false),
                    rel("v0.2.0", false, false)
                ],
                None
            ),
            Some("v0.2.0")
        );
        assert_eq!(pick_release(&[rel("v1.0.0", true, true)], None), None);
        assert_eq!(pick_release(&[rel("nightly", false, false)], None), None);
    }

    #[test]
    fn a_prerelease_user_is_not_moved_back_to_the_last_stable() {
        let list = [
            rel("v0.3.0-pre.2", false, true),
            rel("v0.3.0-pre.1", false, true),
            rel("v0.2.0", false, false),
        ];
        assert_eq!(
            pick_release(&list, Some(&v("v0.3.0-pre.1"))),
            Some("v0.3.0-pre.2")
        );
        assert_eq!(pick_release(&list, Some(&v("v0.3.0-pre.2"))), None);
        // The stable that follows the prerelease line is picked over an older prerelease.
        let list = [
            rel("v0.3.0", false, false),
            rel("v0.3.0-pre.2", false, true),
            rel("v0.2.0", false, false),
        ];
        assert_eq!(
            pick_release(&list, Some(&v("v0.3.0-pre.1"))),
            Some("v0.3.0")
        );
    }

    #[test]
    fn a_stable_user_stays_on_stable_and_never_goes_back() {
        let list = [
            rel("v0.4.0-pre.1", false, true),
            rel("v0.3.0", false, false),
            rel("v0.2.0", false, false),
        ];
        assert_eq!(pick_release(&list, Some(&v("v0.2.0"))), Some("v0.3.0"));
        assert_eq!(pick_release(&list, Some(&v("v0.3.0"))), None);
        assert_eq!(pick_release(&list, Some(&v("v0.5.0"))), None);
        // List order does not matter: the newest by version wins.
        let list = [rel("v0.2.0", false, false), rel("v0.3.0", false, false)];
        assert_eq!(pick_release(&list, Some(&v("v0.1.0"))), Some("v0.3.0"));
    }

    #[test]
    fn the_gate_refuses_older_or_uncomparable_builds() {
        let refused = |i, n| version_gate(i, n, false).unwrap_err();
        let e = refused(Some("v0.3.0"), Some("v0.2.0"));
        assert_eq!(e.code(), ErrorCode::Conflict);
        let msg = e.to_string();
        assert!(msg.contains("v0.2.0") && msg.contains("v0.3.0"), "{msg}");
        assert!(format!("{e:?}").contains("--allow-downgrade"), "{e:?}");
        refused(Some("v0.2.0"), Some("v0.2.0-pre.3"));
        refused(Some("v0.2.0"), None);
        refused(Some("v0.2.0"), Some("garbage"));
        refused(Some("garbage"), Some("v0.2.0"));
        for (i, n) in [
            (Some("v0.3.0"), Some("v0.2.0")),
            (Some("v0.2.0"), None),
            (Some("garbage"), Some("v0.2.0")),
        ] {
            assert_eq!(version_gate(i, n, true).unwrap(), Gate::Proceed);
        }
        assert_eq!(
            version_gate(Some("v0.2.0"), Some("v0.2.0"), false).unwrap(),
            Gate::Same
        );
        assert_eq!(
            version_gate(Some("v0.2.0-pre.3"), Some("v0.2.0"), false).unwrap(),
            Gate::Proceed
        );
        // An install from before VERSION compares with nothing.
        assert_eq!(version_gate(None, None, false).unwrap(), Gate::Proceed);
        assert_eq!(
            version_gate(None, Some("v0.1.0"), false).unwrap(),
            Gate::Proceed
        );
    }

    #[test]
    fn tags_that_cannot_go_into_a_url_are_refused() {
        for ok in ["v0.2.0", "v0.2.0-pre.3", "0.1_a"] {
            assert!(check_tag(ok).is_ok(), "{ok}");
        }
        for bad in [
            "", "..", ".", "-x", "v1/../x", "v1?x=1", "v1 2", "v1%2f", "v1\n",
        ] {
            assert_eq!(
                check_tag(bad).unwrap_err().code(),
                ErrorCode::Validation,
                "{bad}"
            );
        }
    }

    #[test]
    fn options() {
        let o = parse(&["--from".into(), "/t.tgz".into(), "--force".into()]).unwrap();
        assert_eq!(o.from, Some(PathBuf::from("/t.tgz")));
        assert!(o.force);
        assert!(!o.allow_downgrade);
        assert!(
            parse(&["--allow-downgrade".into()])
                .unwrap()
                .allow_downgrade
        );
        assert!(SELF_UPDATE_USAGE.contains("--allow-downgrade"));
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

    /// A Captain home whose `current` is build `old` (with `VERSION` when given), and a throwaway
    /// release key the test env trusts.
    struct Fx {
        d: tempfile::TempDir,
        sk: ed25519_dalek::SigningKey,
        env: Env,
    }

    fn fixture(installed_version: Option<&str>) -> Fx {
        use base64::Engine as _;
        use base64::engine::general_purpose::STANDARD;
        let d = tempfile::tempdir().unwrap();
        let sk = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]);
        let mut der = super::super::layout::ED25519_SPKI_PREFIX.to_vec();
        der.extend_from_slice(sk.verifying_key().as_bytes());
        let pubkey = STANDARD.encode(der);
        let home = d.path().join("home").display().to_string();
        let env = Env::from_pairs([
            ("HOME", d.path().to_str().unwrap()),
            ("CAPTAIN_HOME", home.as_str()),
            ("CAPTAIN_INSTALL_TEST", "1"),
            ("CAPTAIN_INSTALL_TEST_PUBKEY", pubkey.as_str()),
        ]);
        let l = install_layout(&env);
        std::fs::create_dir_all(l.daemon_dir.join("old")).unwrap();
        std::fs::write(l.daemon_dir.join("old/BUILD_HASH"), "old").unwrap();
        if let Some(v) = installed_version {
            std::fs::write(l.daemon_dir.join("old/VERSION"), format!("{v}\n")).unwrap();
        }
        std::os::unix::fs::symlink("old", &l.current).unwrap();
        Fx { d, sk, env }
    }

    impl Fx {
        fn home(&self) -> PathBuf {
            install_layout(&self.env).home
        }

        /// A signed tarball of build `hash` with these extra files; its install.sh lists what sits
        /// next to the tarball it was given. Returns the tarball bytes and the base64 signature.
        fn release(&self, hash: &str, files: &[(&str, &str)]) -> (Vec<u8>, String) {
            use base64::Engine as _;
            use base64::engine::general_purpose::STANDARD;
            use ed25519_dalek::Signer;
            let src = self.d.path().join(format!("src-{hash}"));
            let top = src.join(format!("captain-{hash}"));
            std::fs::create_dir_all(&top).unwrap();
            std::fs::write(top.join("BUILD_HASH"), format!("{hash}\n")).unwrap();
            std::fs::write(
                top.join("install.sh"),
                "ls \"$(dirname \"$2\")\" > \"$CAPTAIN_HOME/seen\"\n",
            )
            .unwrap();
            for (name, text) in files {
                std::fs::write(top.join(name), text).unwrap();
            }
            let tgz = self.d.path().join(format!("{hash}.tgz"));
            let ok = Command::new("tar")
                .arg("-czf")
                .arg(&tgz)
                .arg("-C")
                .arg(&src)
                .arg(format!("captain-{hash}"))
                .status()
                .unwrap();
            assert!(ok.success());
            let bytes = std::fs::read(&tgz).unwrap();
            let sig = STANDARD.encode(self.sk.sign(&bytes).to_bytes());
            (bytes, sig)
        }

        /// The release as a file with its `.sig` next to it, for `--from`.
        fn release_file(&self, hash: &str, files: &[(&str, &str)]) -> PathBuf {
            let (bytes, sig) = self.release(hash, files);
            let path = self.d.path().join(format!("{hash}.tar.gz"));
            std::fs::write(&path, bytes).unwrap();
            std::fs::write(self.d.path().join(format!("{hash}.tar.gz.sig")), sig).unwrap();
            path
        }

        fn run(&self, fetch: &dyn Fetch, args: &[&str]) -> Result<Outcome, CaptainError> {
            let args: Vec<String> = args.iter().map(|&a| a.to_owned()).collect();
            let opts = parse(&args).unwrap();
            let mut say = |_: &str| {};
            run(
                &opts,
                &mut Deps {
                    env: &self.env,
                    fetch,
                    live_runs: &|| 0,
                    macos: false,
                    dry_run: false,
                    say: &mut say,
                },
            )
        }

        fn ran_install_sh(&self) -> bool {
            let seen = self.home().join("seen");
            let ran = seen.exists();
            let _ = std::fs::remove_file(seen);
            ran
        }
    }

    fn no_network() -> Releases {
        Releases(std::collections::HashMap::new())
    }

    fn release_urls(tag: &str, bytes: Vec<u8>, sig: String) -> Vec<(String, Vec<u8>)> {
        let base = format!("https://github.com/{REPO}/releases/download/{tag}");
        let asset = asset_name();
        vec![
            (format!("{base}/{asset}"), bytes),
            (format!("{base}/{asset}.sig"), sig.into_bytes()),
        ]
    }

    #[test]
    fn an_older_signed_build_is_refused_unless_allow_downgrade() {
        let fx = fixture(Some("v0.3.0"));
        let older = fx.release_file("b2", &[("VERSION", "v0.2.0\n")]);
        let from = older.to_str().unwrap();
        let e = fx.run(&no_network(), &["--from", from]).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Conflict);
        assert!(
            e.body.message.contains("v0.2.0") && e.body.message.contains("v0.3.0"),
            "{e:?}"
        );
        assert!(
            e.body
                .hint
                .as_deref()
                .unwrap_or_default()
                .contains("--allow-downgrade")
        );
        assert!(!fx.ran_install_sh());

        let out = fx
            .run(&no_network(), &["--from", from, "--allow-downgrade"])
            .unwrap();
        assert!(
            matches!(out, Outcome::Updated { ref to, .. } if to == "b2"),
            "{out:?}"
        );
        assert!(fx.ran_install_sh());

        // Newer goes through without the flag; a prerelease of the installed version does not.
        let newer = fx.release_file("b4", &[("VERSION", "v0.4.0-pre.1\n")]);
        assert!(
            fx.run(&no_network(), &["--from", newer.to_str().unwrap()])
                .is_ok()
        );
        let pre = fx.release_file("b3p", &[("VERSION", "v0.3.0-pre.9\n")]);
        let e = fx
            .run(&no_network(), &["--from", pre.to_str().unwrap()])
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::Conflict);
    }

    #[test]
    fn an_unversioned_build_cannot_replace_a_versioned_install_without_the_flag() {
        let fx = fixture(Some("v0.3.0"));
        let bare = fx.release_file("dev", &[]);
        let from = bare.to_str().unwrap();
        let e = fx.run(&no_network(), &["--from", from]).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Conflict);
        assert!(!fx.ran_install_sh());
        assert!(
            fx.run(&no_network(), &["--from", from, "--allow-downgrade"])
                .is_ok()
        );

        // An install from before VERSION takes any signed build, as before.
        let legacy = fixture(None);
        let bare = legacy.release_file("dev", &[]);
        assert!(
            legacy
                .run(&no_network(), &["--from", bare.to_str().unwrap()])
                .is_ok()
        );
    }

    #[test]
    fn the_same_version_is_already_installed() {
        let fx = fixture(Some("v0.3.0"));
        let same = fx.release_file("rebuilt", &[("VERSION", "v0.3.0\n")]);
        let out = fx
            .run(&no_network(), &["--from", same.to_str().unwrap()])
            .unwrap();
        assert_eq!(out, Outcome::AlreadyCurrent("old".into()));
        assert!(!fx.ran_install_sh());
    }

    #[test]
    fn a_build_for_another_platform_is_refused() {
        let fx = fixture(Some("v0.3.0"));
        let other = fx.release_file(
            "b4",
            &[("VERSION", "v0.4.0\n"), ("PLATFORM", "plan9-mips\n")],
        );
        let from = other.to_str().unwrap();
        for args in [
            vec!["--from", from],
            vec!["--from", from, "--allow-downgrade", "--force"],
        ] {
            let e = fx.run(&no_network(), &args).unwrap_err();
            assert_eq!(e.code(), ErrorCode::Validation);
            assert!(e.body.message.contains("plan9-mips"), "{e:?}");
        }
        assert!(!fx.ran_install_sh());
        let here = fx.release_file("b5", &[("VERSION", "v0.4.0\n"), ("PLATFORM", &platform())]);
        assert!(
            fx.run(&no_network(), &["--from", here.to_str().unwrap()])
                .is_ok()
        );
    }

    #[test]
    fn bad_tags_are_refused_before_any_download() {
        let fx = fixture(Some("v0.3.0"));
        for tag in ["../../evil", "v1?x", ""] {
            let e = fx.run(&no_network(), &["--version", tag]).unwrap_err();
            assert_eq!(e.code(), ErrorCode::Validation, "{tag}");
        }
        // A tag from the release list is checked the same way.
        let list =
            serde_json::json!([{ "tag_name": "v9.0.0/../x", "draft": false, "prerelease": false }]);
        let fetch = Releases(
            [(
                format!("https://api.github.com/repos/{REPO}/releases?per_page=20"),
                list.to_string().into_bytes(),
            )]
            .into_iter()
            .collect(),
        );
        // Not semver, so it is not even a candidate.
        let out = fx.run(&fetch, &[]).unwrap();
        assert_eq!(out, Outcome::AlreadyCurrent("old".into()));
    }

    #[test]
    fn an_older_version_tag_is_refused_before_the_download() {
        let fx = fixture(Some("v0.3.0"));
        let e = fx.run(&no_network(), &["--version", "v0.2.0"]).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Conflict);
        // With the flag it downloads (and here finds nothing).
        let e = fx
            .run(&no_network(), &["--version", "v0.2.0", "--allow-downgrade"])
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::Internal);
    }

    #[test]
    fn a_release_whose_tarball_is_another_version_is_refused() {
        // A tampered release list or a re-labelled release: the tag says newer, the signed file
        // says older.
        let fx = fixture(Some("v0.3.0"));
        let (bytes, sig) = fx.release("b2", &[("VERSION", "v0.2.0\n")]);
        let list = serde_json::json!([
            { "tag_name": "v0.4.0", "draft": false, "prerelease": false },
            { "tag_name": "v0.3.0", "draft": false, "prerelease": false },
        ]);
        let mut urls = release_urls("v0.4.0", bytes, sig);
        urls.push((
            format!("https://api.github.com/repos/{REPO}/releases?per_page=20"),
            list.to_string().into_bytes(),
        ));
        let fetch = Releases(urls.into_iter().collect());
        for args in [&[][..], &["--allow-downgrade"][..]] {
            let e = fx.run(&fetch, args).unwrap_err();
            assert_eq!(e.code(), ErrorCode::Validation);
            assert!(
                e.body.message.contains("v0.4.0 carries a build of v0.2.0"),
                "{e:?}"
            );
        }
        assert!(!fx.ran_install_sh());
    }

    #[test]
    fn the_latest_newer_release_is_installed_and_nothing_when_none_is_newer() {
        let fx = fixture(Some("v0.3.0-pre.1"));
        let (bytes, sig) = fx.release("b3p2", &[("VERSION", "v0.3.0-pre.2\n")]);
        let list = serde_json::json!([
            { "tag_name": "v0.3.0-pre.2", "draft": false, "prerelease": true },
            { "tag_name": "v0.3.0-pre.1", "draft": false, "prerelease": true },
            { "tag_name": "v0.2.0", "draft": false, "prerelease": false },
        ]);
        let mut urls = release_urls("v0.3.0-pre.2", bytes, sig);
        urls.push((
            format!("https://api.github.com/repos/{REPO}/releases?per_page=20"),
            list.to_string().into_bytes(),
        ));
        let fetch = Releases(urls.into_iter().collect());
        let out = fx.run(&fetch, &[]).unwrap();
        assert!(
            matches!(out, Outcome::Updated { ref to, .. } if to == "b3p2"),
            "{out:?}"
        );

        let newest = fixture(Some("v0.3.0-pre.2"));
        assert_eq!(
            newest.run(&fetch, &[]).unwrap(),
            Outcome::AlreadyCurrent("old".into())
        );
        assert!(!newest.ran_install_sh());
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
