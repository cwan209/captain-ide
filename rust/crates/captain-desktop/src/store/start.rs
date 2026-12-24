//! Starting captaind when the app opens and nothing answers: the same way a person would, with
//! `capi daemon start` (the launchd agent that install.sh set up), so the daemon outlives the app and
//! keeps one owner (launchd). With no agent for this home (a fresh home, or after
//! `capi daemon uninstall`) launchd has nothing to start, so the app runs `capi daemon run` itself,
//! detached, logging to `<home>/logs/captaind.desktop.log`: it changes nothing in launchd and keeps
//! running after the app quits, with the proxy and PATH of the person's shell (`shell_env.rs`).
//! Once per app run, and again when that daemon died: nothing else
//! brings back one that launchd does not know, and every agent stood still until the app was opened
//! anew (12/23). One that was stopped stays down. `CAPTAIN_DESKTOP_NO_START=1` turns it off.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::shell_env;
use crate::{t, tf};
use captain_client::Env;
use captain_protocol::{CaptainError, ErrorCode};

/// Which `capi` to run: `$CAPTAIN_CAPI`, else one next to this app's binary, else install.sh's
/// (`$CAPTAIN_HOME/daemon/current/bin/capi`, then the `~/.local/bin/capi` shim), else `capi` on
/// PATH. An app opened from Finder or the Dock gets no `~/.local/bin` on PATH, so PATH comes last.
#[must_use]
pub fn capi_path(env: &Env, own_exe: Option<&Path>) -> PathBuf {
    if let Some(p) = env.get("CAPTAIN_CAPI").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let installed = env.captain_home().join("daemon/current/bin/capi");
    let shim = env
        .get("HOME")
        .map(|h| Path::new(h).join(".local/bin/capi"));
    own_exe
        .and_then(Path::parent)
        .map(|dir| dir.join("capi"))
        .into_iter()
        .chain([installed])
        .chain(shim)
        .find(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("capi"))
}

/// Worth starting the daemon for this error: nothing listens on the socket (not a refusal from a
/// daemon that is there, and not a version mismatch).
#[must_use]
pub fn should_start(env: &Env, e: &CaptainError) -> bool {
    e.body.code == ErrorCode::DaemonUnavailable
        && e.body.message.contains("not running")
        && env.get("CAPTAIN_DESKTOP_NO_START") != Some("1")
}

/// Whether the daemon that answers, `build` since `started`, runs older code than the `capi` on disk.
/// Two local builds are both `dev`, so a new app worked with yesterday's daemon and only a page that
/// asked for something newer said "unknown method" (exploratory LD69, 12/24). A release needs no such
/// look: its installer restarts the daemon.
#[must_use]
pub fn rebuilt_since(env: &Env, build: Option<&str>, started: Option<&str>) -> bool {
    if captain_client::env::COMPILED_BUILD_HASH != "dev" || build != Some("dev") {
        return false;
    }
    let exe = std::env::current_exe().ok();
    let on_disk = std::fs::metadata(capi_path(env, exe.as_deref()))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| jiff::Timestamp::try_from(t).ok());
    let started = started.and_then(|s| s.parse::<jiff::Timestamp>().ok());
    on_disk
        .zip(started)
        .is_some_and(|(disk, daemon)| disk > daemon)
}

/// Between two starts: a daemon that dies at once is not started in a loop.
const PAUSE: Duration = Duration::from_secs(20);

/// How long a daemon that was asked to stop may take.
const STOPS_WITHIN: Duration = Duration::from_secs(15);

/// Whether to start it now. `last`: when this app did so before.
#[must_use]
pub fn is_due(env: &Env, last: Option<Instant>) -> bool {
    // A daemon that stops takes its pid file along; one that died leaves it.
    last.is_none_or(|t| t.elapsed() >= PAUSE && env.captain_home().join("captaind.pid").exists())
}

/// Runs `capi daemon start` and waits for it (launchctl returns quickly); with no agent to start,
/// runs the daemon in the background instead. Returns what to show when neither worked.
pub fn start_daemon(env: &Env) -> Result<(), String> {
    through_launchd(env, "start")
}

/// Stops the daemon that runs and starts it again, the way `start_daemon` starts one. Blocks.
pub fn restart_daemon(env: &Env) -> Result<(), String> {
    through_launchd(env, "restart")
}

fn through_launchd(env: &Env, verb: &str) -> Result<(), String> {
    let exe = std::env::current_exe().ok();
    let capi = capi_path(env, exe.as_deref());
    let out = Command::new(&capi)
        .args(["daemon", verb])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| tf!("无法运行 {}：{e}", "Cannot run {}: {e}", capi.display()))?;
    if out.status.success() {
        return Ok(());
    }
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if no_agent(&said) {
        // Before the old daemon goes: a slow profile then costs no time without one.
        let shell = shell_env::missing(env);
        if verb == "restart" {
            stop_own(env)?;
        }
        return run_detached(env, &capi, shell);
    }
    let first = said
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    Err(tf!(
        "capi daemon {verb} 失败：{first}",
        "capi daemon {verb} failed: {first}"
    ))
}

/// Asks this home's daemon to stop, by the pid it wrote itself, and waits until it did: it takes
/// its pid file along.
fn stop_own(env: &Env) -> Result<(), String> {
    let file = env.captain_home().join("captaind.pid");
    let Some(pid) = std::fs::read_to_string(&file)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
    else {
        return Ok(());
    };
    // One that is gone already is stopped too.
    let _ = Command::new("/bin/kill")
        .arg(pid.to_string())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let asked = Instant::now();
    while file.exists() {
        if asked.elapsed() > STOPS_WITHIN {
            return Err(t!("无法停下 Captain 后台", "Cannot stop the Captain daemon").to_owned());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// launchd's answer when this home has no agent to start.
#[must_use]
pub fn no_agent(said: &str) -> bool {
    said.contains("Could not find service")
        || said.contains("No such process")
        || said.contains("only works on macOS")
}

fn run_detached(
    env: &Env,
    capi: &Path,
    shell: Result<BTreeMap<String, String>, String>,
) -> Result<(), String> {
    let logs = env.captain_home().join("logs");
    let mut log = std::fs::create_dir_all(&logs)
        .and_then(|()| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(logs.join("captaind.desktop.log"))
        })
        .map_err(|e| tf!("无法写 {}：{e}", "Cannot write {}: {e}", logs.display()))?;
    let err = log
        .try_clone()
        .map_err(|e| tf!("无法写 {}：{e}", "Cannot write {}: {e}", logs.display()))?;
    let more = shell.unwrap_or_else(|why| {
        let _ = writeln!(log, "Captain.app: {why}");
        BTreeMap::new()
    });
    // Not waited on: the daemon outlives this call (and the app); the store sees it on the socket.
    Command::new(capi)
        .args(["daemon", "run"])
        .envs(more)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(err)
        // Ctrl-C on an app run from a terminal reaches everything in the app's group.
        .process_group(0)
        .spawn()
        .map(drop)
        .map_err(|e| {
            tf!(
                "capi daemon run 启动失败：{e}",
                "capi daemon run failed to start: {e}"
            )
        })
}

/// The `.app` this process runs from, when it runs from one.
#[must_use]
pub fn own_bundle(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
}

/// Opens the (replaced) bundle again once this process has quit. `-n`: another old copy of the
/// same bundle id may still run, and plain `open` would only bring that one forward. `CAPTAIN_HOME`
/// is named with `--env` so a dev or demo home's app comes back on that home whatever environment
/// `open` hands on. The caller quits right after.
pub fn reopen_after_quit(env: &Env) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let app = own_bundle(&exe).ok_or_else(|| {
        t!("不是从 Captain.app 运行的", "Not running from Captain.app").to_owned()
    })?;
    let home = env
        .get("CAPTAIN_HOME")
        .map(|h| format!("CAPTAIN_HOME={h}"))
        .unwrap_or_default();
    Command::new("/bin/sh")
        .arg("-c")
        .arg(
            r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done
if [ -n "$3" ]; then exec open -n --env "$3" "$2"; else exec open -n "$2"; fi"#,
        )
        .arg("reopen")
        .arg(std::process::id().to_string())
        .arg(&app)
        .arg(home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_again_only_a_daemon_that_died() {
        let home = tempfile::tempdir().unwrap();
        let env = Env::from_pairs([("CAPTAIN_HOME", home.path().to_str().unwrap())]);
        let long_ago = Instant::now().checked_sub(PAUSE);
        assert!(is_due(&env, None));
        assert!(!is_due(&env, long_ago), "it was stopped");
        std::fs::write(home.path().join("captaind.pid"), "1").unwrap();
        assert!(is_due(&env, long_ago));
        assert!(!is_due(&env, Some(Instant::now())), "just started");
    }

    #[test]
    fn picks_capi_and_starts_only_when_nothing_listens() {
        let env = Env::from_pairs([("CAPTAIN_CAPI", "/opt/capi")]);
        assert_eq!(capi_path(&env, None), PathBuf::from("/opt/capi"));
        let none = Env::from_pairs([]);
        assert_eq!(
            capi_path(&none, Some(Path::new("/nowhere/captain-desktop"))),
            PathBuf::from("capi")
        );
        let down = CaptainError::new(
            ErrorCode::DaemonUnavailable,
            "captaind is not running (ENOENT at /x/captaind.sock)",
        );
        assert!(should_start(&none, &down));
        let off = Env::from_pairs([("CAPTAIN_DESKTOP_NO_START", "1")]);
        assert!(!should_start(&off, &down));
        let rejected = CaptainError::new(
            ErrorCode::DaemonUnavailable,
            "captaind closed the connection",
        );
        assert!(!should_start(&none, &rejected));
        assert!(no_agent(
            "Could not find service \"dev.captain.daemon.x\" in domain for user gui: 501"
        ));
        assert!(!no_agent("Bootstrap failed: 5: Input/output error"));
    }

    #[test]
    fn a_local_build_newer_than_the_daemon_is_noticed() {
        let dir = tempfile::tempdir().unwrap();
        let capi = dir.path().join("capi");
        std::fs::write(&capi, "").unwrap();
        let env = Env::from_pairs([("CAPTAIN_CAPI", capi.to_str().unwrap())]);
        let old = |build, started| rebuilt_since(&env, build, started);
        assert!(old(Some("dev"), Some("2026-12-23T08:00:00.000Z")));
        assert!(!old(Some("dev"), Some("2999-01-01T00:00:00.000Z")));
        assert!(
            !old(Some("f92ce74"), Some("2026-12-23T08:00:00.000Z")),
            "a release"
        );
        assert!(!old(Some("dev"), None));
        std::fs::remove_file(&capi).unwrap();
        assert!(
            !old(Some("dev"), Some("2026-12-23T08:00:00.000Z")),
            "nothing to restart into"
        );
    }

    #[test]
    fn finds_its_own_bundle() {
        let exe = Path::new("/Users/x/Applications/Captain.app/Contents/MacOS/captain-desktop");
        assert_eq!(
            own_bundle(exe),
            Some(PathBuf::from("/Users/x/Applications/Captain.app"))
        );
        assert_eq!(
            own_bundle(Path::new("/repo/target/debug/captain-desktop")),
            None
        );
    }

    #[test]
    fn finds_the_installed_capi_without_path() {
        let d = tempfile::tempdir().unwrap();
        let (home, cap) = (d.path().join("u"), d.path().join("c"));
        let env = |h: &Path, c: &Path| {
            let (h, c) = (h.display().to_string(), c.display().to_string());
            Env::from_pairs([("HOME", h.as_str()), ("CAPTAIN_HOME", c.as_str())])
        };
        let e = env(&home, &cap);
        assert_eq!(capi_path(&e, None), PathBuf::from("capi"));
        let shim = home.join(".local/bin/capi");
        std::fs::create_dir_all(shim.parent().unwrap()).unwrap();
        std::fs::write(&shim, "").unwrap();
        assert_eq!(capi_path(&e, None), shim);
        let installed = cap.join("daemon/current/bin/capi");
        std::fs::create_dir_all(installed.parent().unwrap()).unwrap();
        std::fs::write(&installed, "").unwrap();
        assert_eq!(capi_path(&e, None), installed);
    }

    /// The daemon of an app opened from the Dock could not push: it had no proxy (12/24).
    #[test]
    fn a_daemon_without_an_agent_starts_with_the_proxy_of_the_shell() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = tempfile::tempdir().unwrap();
        let script = |name: &str, text: &str| {
            let p = d.path().join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{text}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p.display().to_string()
        };
        let told = d.path().join("told");
        let file = told.display();
        let capi = script(
            "capi",
            &format!(
                "[ \"$2\" = start ] && echo 'Could not find service' && exit 1\nprintf %s \"$HTTPS_PROXY\" > '{file}.new' && mv '{file}.new' '{file}'"
            ),
        );
        let shell = script("shell", "export HTTPS_PROXY=http://proxy:1\neval \"$2\"");
        let home = d.path().display().to_string();
        let env = Env::from_pairs([
            ("CAPTAIN_CAPI", capi.as_str()),
            ("CAPTAIN_HOME", home.as_str()),
            ("SHELL", shell.as_str()),
        ]);
        start_daemon(&env).unwrap();
        let asked = Instant::now();
        while !told.exists() && asked.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(std::fs::read_to_string(&told).unwrap(), "http://proxy:1");
    }
}
