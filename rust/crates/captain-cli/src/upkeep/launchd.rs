//! The user `LaunchAgent` that keeps the daemon running (§7.1), and `capi daemon <verb>`.
//!
//! v2's agent runs `<capi> daemon run`; a TS install's ran `<node> <captaind entry> run`. Doctor and
//! uninstall read both.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use captain_protocol::network_env::NETWORK_ENV;

use super::Env;
use super::checks::on_path;

pub const LAUNCHD_LABEL: &str = "dev.captain.daemon";

#[derive(Debug, Clone)]
pub struct PlistInput {
    pub label: String,
    pub program: Vec<String>,
    pub home: PathBuf,
    pub logs_dir: PathBuf,
    /// PATH for the daemon and every agent it starts: launchd's default lacks claude, brew's git…
    pub path: String,
    pub extra_env: BTreeMap<String, String>,
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn unxml(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&gt;", ">")
        .replace("&lt;", "<")
        .replace("&amp;", "&")
}

/// Starts at login, restarted after a crash but not after a clean exit
/// (`KeepAlive.SuccessfulExit=false`), throttled to one start per 5 s, not App-Napped.
#[must_use]
pub fn build_plist(p: &PlistInput) -> String {
    let mut env: Vec<(String, String)> = vec![
        ("CAPTAIN_HOME".into(), p.home.display().to_string()),
        ("PATH".into(), p.path.clone()),
    ];
    env.extend(p.extra_env.iter().map(|(k, v)| (k.clone(), v.clone())));
    let env_xml: Vec<String> = env
        .iter()
        .map(|(k, v)| {
            format!(
                "      <key>{}</key>\n      <string>{}</string>",
                xml(k),
                xml(v)
            )
        })
        .collect();
    let args: Vec<String> = p
        .program
        .iter()
        .map(|a| format!("      <string>{}</string>", xml(a)))
        .collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
  <dict>
    <key>Label</key>
    <string>{label}</string>
    <key>ProgramArguments</key>
    <array>
{args}
    </array>
    <key>EnvironmentVariables</key>
    <dict>
{env}
    </dict>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
      <key>SuccessfulExit</key>
      <false/>
    </dict>
    <key>ThrottleInterval</key>
    <integer>5</integer>
    <key>ProcessType</key>
    <string>Interactive</string>
    <key>StandardOutPath</key>
    <string>{out}</string>
    <key>StandardErrorPath</key>
    <string>{err}</string>
  </dict>
</plist>
"#,
        label = xml(&p.label),
        args = args.join("\n"),
        env = env_xml.join("\n"),
        out = xml(&p.logs_dir.join("captaind.out.log").display().to_string()),
        err = xml(&p.logs_dir.join("captaind.err.log").display().to_string()),
    )
}

/// The dev daemon (`~/.captain-dev`) and other homes get their own label, beside the real one.
#[must_use]
pub fn label_for(home: &Path) -> String {
    let name = home
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if name == ".captain" {
        return LAUNCHD_LABEL.to_owned();
    }
    let clean: String = name
        .strip_prefix('.')
        .unwrap_or(&name)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("{LAUNCHD_LABEL}.{clean}")
}

#[must_use]
pub fn plist_path(env: &Env, label: &str) -> PathBuf {
    let home = env
        .get("HOME")
        .map_or_else(|| PathBuf::from("/"), PathBuf::from);
    home.join("Library")
        .join("LaunchAgents")
        .join(format!("{label}.plist"))
}

/// The installing shell's PATH as the daemon records it, without the folders a Claude Code session
/// put there for itself. When an agent runs the install its PATH starts with, for example,
/// `~/.claude/rm-guard/<hash>`: kept, every agent of the daemon would run another session's
/// commands, and lose them when that folder goes.
///
/// Such folders are per session or per version, so they sit at least two levels below the config
/// folder. A folder right below it (`~/.claude/bin`) is one a person's shell can add, and
/// `~/.claude/local` is where Claude Code itself may be installed.
#[must_use]
pub fn daemon_path(env: &Env) -> String {
    let default = env.get("HOME").map(|h| Path::new(h).join(".claude"));
    let moved = env
        .get("CLAUDE_CONFIG_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from);
    let configs: Vec<PathBuf> = default.into_iter().chain(moved).collect();
    let of_a_session = |dir: &str| {
        configs.iter().any(|c| {
            Path::new(dir)
                .strip_prefix(c)
                .is_ok_and(|below| below.components().count() >= 2 && !below.starts_with("local"))
        })
    };
    env.get("PATH")
        .unwrap_or("/usr/bin:/bin")
        .split(':')
        .filter(|dir| !of_a_session(dir))
        .collect::<Vec<_>>()
        .join(":")
}

/// [`daemon_path`], with the folders of the programs only the plist `before` could find added at the
/// end. An upgrade started over ssh, by a schedule or by an agent has a shorter PATH than the shell
/// Captain was installed from; written as it is, no agent could start any more.
#[must_use]
pub fn path_keeping(env: &Env, before: &str) -> String {
    let mut path = daemon_path(env);
    let old = plist_env_value(before, "PATH").unwrap_or_default();
    for program in ["claude", "codex", "agy", "git", "gh"] {
        if !on_path(program, Some(&path)).is_empty() {
            continue;
        }
        let kept = on_path(program, Some(&old));
        if let Some(dir) = kept.first().and_then(|p| p.parent()) {
            path = format!("{path}:{}", dir.display());
        }
    }
    path
}

/// Where Claude keeps its sign-in and its sessions. Without it the daemon that launchd starts runs
/// Claude on the default directory, and finds none of the sessions of a daemon started by hand.
const CLAUDE_CONFIG_DIR: &str = "CLAUDE_CONFIG_DIR";

/// Variables the installed daemon needs from the installer (§7.8), and daemon settings an install
/// beside the real one keeps across launchd restarts. Only those set are written.
const PLIST_ENV_KEYS: [&str; 8] = [
    "CAPTAIN_BUILD_HASH",
    "CAPTAIN_CAP_PATH",
    "CAPTAIN_WORKSPACE",
    "CAPTAIN_WEB_PORT",
    "CAPTAIN_DEFAULT_MODEL",
    "CAPTAIN_CAPTAIN_MODEL",
    "CAPTAIN_GITHUB_WATCH",
    CLAUDE_CONFIG_DIR,
];

/// Kept from the old plist on re-install when the environment doesn't set them; the build hash and
/// capi path always come from this install.
const KEPT_PLIST_KEYS: [&str; 6] = [
    "CAPTAIN_WORKSPACE",
    "CAPTAIN_WEB_PORT",
    "CAPTAIN_DEFAULT_MODEL",
    "CAPTAIN_CAPTAIN_MODEL",
    "CAPTAIN_GITHUB_WATCH",
    CLAUDE_CONFIG_DIR,
];

#[must_use]
pub fn plist_extra_env(env: &Env, before: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for key in PLIST_ENV_KEYS.into_iter().chain(NETWORK_ENV) {
        if let Some(v) = env.get(key).filter(|v| !v.is_empty())
            && !(key == "CAPTAIN_BUILD_HASH" && v == "dev")
        {
            out.insert(key.to_owned(), v.to_owned());
        }
    }
    // All of them or none: half of an old proxy setting beside a new one helps nobody.
    let network = NETWORK_ENV
        .into_iter()
        .filter(|_| !NETWORK_ENV.iter().any(|k| out.contains_key(*k)))
        .collect::<Vec<_>>();
    for key in KEPT_PLIST_KEYS.into_iter().chain(network) {
        if !out.contains_key(key)
            && let Some(old) = plist_env_value(before, key)
        {
            out.insert(key.to_owned(), old);
        }
    }
    out
}

/// Only for this user: a proxy's address may hold a password.
pub fn write_plist(path: &Path, content: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    f.write_all(content.as_bytes())
}

/// One `EnvironmentVariables` value from a plist we wrote.
#[must_use]
pub fn plist_env_value(plist: &str, key: &str) -> Option<String> {
    let start = plist.find(&format!("<key>{key}</key>"))? + key.len() + "<key></key>".len();
    let rest = plist[start..].trim_start();
    let rest = rest.strip_prefix("<string>")?;
    let end = rest.find('<')?;
    rest[end..]
        .starts_with("</string>")
        .then(|| unxml(&rest[..end]))
}

/// `ProgramArguments` of a plist we wrote.
#[must_use]
pub fn plist_program(plist: &str) -> Vec<String> {
    let Some(i) = plist.find("<key>ProgramArguments</key>") else {
        return Vec::new();
    };
    let rest = &plist[i..];
    let (Some(a), Some(b)) = (rest.find("<array>"), rest.find("</array>")) else {
        return Vec::new();
    };
    if b < a {
        return Vec::new();
    }
    rest[a + "<array>".len()..b]
        .split("<string>")
        .skip(1)
        .filter_map(|s| s.split_once("</string>").map(|(v, _)| unxml(v)))
        .collect()
}

/// From here on a Ctrl-C, a closed terminal or a TERM does not end this process. Between unloading
/// the old daemon and loading the new one it would leave none running, and nothing starts it again.
pub fn finish_despite_signals() -> std::io::Result<()> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    let seen = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    for signal in [SIGHUP, SIGINT, SIGTERM] {
        signal_hook::flag::register(signal, seen.clone())?;
    }
    Ok(())
}

/// `launchctl` with its combined output.
#[must_use]
pub fn launchctl(args: &[&str]) -> (bool, String) {
    use std::os::unix::process::CommandExt as _;
    // A process group of its own: the terminal sends Ctrl-C to everything in ours.
    let mut launchctl = std::process::Command::new("launchctl");
    match launchctl.args(args).process_group(0).output() {
        Ok(o) => (
            o.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ),
        ),
        Err(e) => (false, e.to_string()),
    }
}

/// Polls `launchctl print` until the job is gone (bootout returns before it is), or, given the
/// booted-out daemon's pid, until another daemon runs in its place; false on timeout.
#[must_use]
pub fn wait_until_unloaded(
    target: &str,
    old_pid: Option<u32>,
    tries: u32,
    every: Duration,
) -> bool {
    for _ in 0..tries {
        let (loaded, print) = launchctl(&["print", target]);
        if !loaded || old_pid.is_some() && job_pid(&print).is_some_and(|p| Some(p) != old_pid) {
            return true;
        }
        std::thread::sleep(every);
    }
    false
}

/// The pid in `launchctl print`'s answer, `None` while the job runs no process.
#[must_use]
pub fn job_pid(print: &str) -> Option<u32> {
    print.lines().find_map(|l| {
        l.trim()
            .strip_prefix("pid = ")
            .and_then(|p| p.trim().parse().ok())
    })
}

/// Loads the agent from `plist` (`RunAtLoad` starts the daemon). bootstrap fails with
/// "5: Input/output error" while a bootout is still settling, so it is retried; and it fails too
/// when someone else loaded the same plist meanwhile (Captain.app's `capi daemon start` during an
/// upgrade's `daemon install`): that counts once the job runs a process other than `old_pid`, the
/// daemon the caller booted out. `run` is `launchctl`; tests stand in.
pub fn bootstrap(
    run: &dyn Fn(&[&str]) -> (bool, String),
    domain: &str,
    target: &str,
    plist: &str,
    old_pid: Option<u32>,
    every: Duration,
) -> (bool, String) {
    let mut r = run(&["bootstrap", domain, plist]);
    for _ in 0..5 {
        if r.0 {
            return r;
        }
        let (loaded, print) = run(&["print", target]);
        if loaded && job_pid(&print).is_some_and(|p| Some(p) != old_pid) {
            return (true, format!("{target} was loaded meanwhile"));
        }
        std::thread::sleep(every);
        r = run(&["bootstrap", domain, plist]);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_retries_and_accepts_a_concurrent_load() {
        use std::cell::RefCell;
        let calls = RefCell::new(Vec::<String>::new());
        let zero = Duration::ZERO;
        // Fails twice while the bootout settles, then loads.
        let flaky = |a: &[&str]| {
            calls.borrow_mut().push(a[0].to_owned());
            let boots = calls.borrow().iter().filter(|c| *c == "bootstrap").count();
            (
                a[0] == "bootstrap" && boots == 3,
                "5: Input/output error".to_owned(),
            )
        };
        assert!(bootstrap(&flaky, "gui/501", "gui/501/x", "/p", None, zero).0);
        // Someone else loaded it: bootstrap keeps failing, print finds a new daemon running.
        let other = |a: &[&str]| {
            (
                a[0] == "print",
                "\tstate = running\n\tpid = 42\n".to_owned(),
            )
        };
        let r = bootstrap(&other, "gui/501", "gui/501/x", "/p", Some(7), zero);
        assert!(r.0 && r.1.contains("meanwhile"), "{r:?}");
        // Still the old daemon (bootout not done), or no process yet: not done.
        assert!(!bootstrap(&other, "gui/501", "gui/501/x", "/p", Some(42), zero).0);
        let idle = |a: &[&str]| (a[0] == "print", "\tstate = not running\n".to_owned());
        assert!(!bootstrap(&idle, "gui/501", "gui/501/x", "/p", None, zero).0);
        // Never loads: the last error comes back.
        let never = |_: &[&str]| (false, "5: Input/output error".to_owned());
        assert_eq!(
            bootstrap(&never, "gui/501", "gui/501/x", "/p", None, zero),
            (false, "5: Input/output error".to_owned())
        );
    }

    #[test]
    fn plist_round_trips_env_and_program() {
        let p = build_plist(&PlistInput {
            label: "dev.captain.daemon".into(),
            program: vec![
                "/u/.captain/daemon/current/bin/capi".into(),
                "daemon".into(),
                "run".into(),
            ],
            home: "/u/.captain".into(),
            logs_dir: "/u/.captain/logs".into(),
            path: "/opt/homebrew/bin:/usr/bin".into(),
            extra_env: BTreeMap::from([("CAPTAIN_WORKSPACE".into(), "/u/repos/a&b".into())]),
        });
        assert_eq!(
            plist_program(&p),
            ["/u/.captain/daemon/current/bin/capi", "daemon", "run"]
        );
        assert_eq!(
            plist_env_value(&p, "CAPTAIN_WORKSPACE").as_deref(),
            Some("/u/repos/a&b")
        );
        assert_eq!(
            plist_env_value(&p, "PATH").as_deref(),
            Some("/opt/homebrew/bin:/usr/bin")
        );
        assert_eq!(plist_env_value(&p, "NOPE"), None);
        assert!(p.contains("<key>SuccessfulExit</key>\n      <false/>"));
    }

    #[test]
    fn a_reinstall_with_a_short_path_still_finds_claude() {
        let d = tempfile::tempdir().unwrap();
        let bin = d.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let program = |name: &str| {
            let p = bin.join(name);
            std::fs::write(&p, "#!/bin/sh\n").unwrap();
            let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
            std::fs::set_permissions(&p, mode).unwrap();
        };
        let had = bin.display().to_string();
        let before = format!("<key>PATH</key>\n<string>/gone:{had}</string>");
        let path = |now: &str| path_keeping(&Env::from_pairs([("PATH", now)]), &before);
        assert_eq!(path("/nothing"), "/nothing");
        program("claude");
        program("gh");
        assert_eq!(path("/nothing"), format!("/nothing:{had}"));
        assert_eq!(path(&had), had);
    }

    #[test]
    fn the_daemon_path_leaves_out_folders_of_a_claude_session() {
        let path = |pairs: &[(&str, &str)]| daemon_path(&Env::from_pairs(pairs.iter().copied()));
        let own = "/u/.local/bin:/u/.claude/local:/u/.claude/local/node_modules/.bin:/u/.claude/bin:/u/.claude-x/a/b:/opt/homebrew/bin:/usr/bin";
        assert_eq!(path(&[("HOME", "/u"), ("PATH", own)]), own);
        let session = format!(
            "/u/.claude/rm-guard/e8ca4d0b:{own}:/u/.claude/plugins/cache/p/1.0/bin:/alt/rm-guard/1/"
        );
        assert_eq!(
            path(&[
                ("HOME", "/u"),
                ("CLAUDE_CONFIG_DIR", "/alt"),
                ("PATH", &session)
            ]),
            own
        );
        assert_eq!(path(&[("HOME", "/u")]), "/usr/bin:/bin");
    }

    #[test]
    fn ts_plist_is_read_too() {
        let ts = "<key>ProgramArguments</key>\n    <array>\n      <string>/n/node</string>\n      <string>/e/main.ts</string>\n      <string>run</string>\n    </array>";
        assert_eq!(plist_program(ts), ["/n/node", "/e/main.ts", "run"]);
    }

    #[test]
    fn labels() {
        assert_eq!(label_for(Path::new("/u/.captain")), "dev.captain.daemon");
        assert_eq!(
            label_for(Path::new("/u/.captain-dev")),
            "dev.captain.daemon.captain-dev"
        );
        assert_eq!(
            label_for(Path::new("/t/captain demo")),
            "dev.captain.daemon.captain-demo"
        );
    }

    #[test]
    fn reinstall_keeps_settings_but_not_the_build() {
        let before = build_plist(&PlistInput {
            label: "l".into(),
            program: vec![],
            home: "/h".into(),
            logs_dir: "/h/logs".into(),
            path: "/bin".into(),
            extra_env: BTreeMap::from([
                ("CAPTAIN_WORKSPACE".into(), "/ws".into()),
                ("CAPTAIN_BUILD_HASH".into(), "old".into()),
                ("CLAUDE_CONFIG_DIR".into(), "/u/.claude-work".into()),
            ]),
        });
        let env = Env::from_pairs([("CAPTAIN_BUILD_HASH", "dev"), ("CAPTAIN_WEB_PORT", "4800")]);
        let out = plist_extra_env(&env, &before);
        assert_eq!(
            out,
            BTreeMap::from([
                ("CAPTAIN_WEB_PORT".into(), "4800".into()),
                ("CAPTAIN_WORKSPACE".into(), "/ws".into()),
                ("CLAUDE_CONFIG_DIR".into(), "/u/.claude-work".into()),
            ])
        );
    }

    #[test]
    fn a_proxy_of_the_installing_shell_is_kept_until_another_replaces_it() {
        let plist = |extra_env| {
            build_plist(&PlistInput {
                label: "l".into(),
                program: vec!["/capi".into()],
                home: "/h".into(),
                logs_dir: "/h/logs".into(),
                path: "/bin".into(),
                extra_env,
            })
        };
        let first = Env::from_pairs([("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", ".corp")]);
        let set = plist_extra_env(&first, "");
        assert_eq!(set["HTTPS_PROXY"], "http://p:1");
        let upgraded = plist_extra_env(&Env::from_pairs([("HOME", "/u")]), &plist(set.clone()));
        assert_eq!(upgraded, set);
        let moved = Env::from_pairs([("https_proxy", "http://q:2")]);
        let now = plist_extra_env(&moved, &plist(set));
        assert_eq!(
            now,
            BTreeMap::from([("https_proxy".into(), "http://q:2".into())])
        );
    }
}
