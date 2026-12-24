//! What the person's terminal has and an app opened from the Dock does not: the way through a
//! company's proxy, their PATH, and how Claude and `gh` are signed in. A daemon this app starts
//! itself (no launchd agent) inherits the app's environment, so its pushes and agents could not reach the
//! network though the same command worked in a terminal (12/24). So their login shell is asked once
//! per start, the way editors do it.
//!
//! A proxy's address may hold a password, and there are tokens: no value from here is
//! logged or shown.

use std::collections::BTreeMap;
use std::io::BufReader;
use std::os::unix::process::CommandExt as _;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use captain_client::Env;
use captain_protocol::network_env::NETWORK_ENV;

/// A profile that takes longer, or waits for an answer, must not keep Captain from starting.
const WITHIN: Duration = Duration::from_secs(10);
/// Around the variables: a profile may print things of its own.
const FROM: &str = "captain-env-from";
const TO: &str = "captain-env-to";
/// Where Claude, `gh` and git find their sign-in and settings when that is not the usual place.
/// Without them the daemon is signed out though the person's terminal is not. Each is taken from the
/// shell only where the app has none: a profile that starts an ssh agent of its own must not
/// replace the one that has the keys.
const SIGN_IN: [&str; 10] = [
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "GH_HOST",
    "GH_CONFIG_DIR",
    "XDG_CONFIG_HOME",
    "SSH_AUTH_SOCK",
];

/// What a daemon started by this app needs on top of the app's own environment. `Err` says why the
/// shell could not be asked; the daemon starts all the same.
pub fn missing(env: &Env) -> Result<BTreeMap<String, String>, String> {
    // Every shell sets it: opened from a terminal, the app has that terminal's settings already.
    if env.get("SHLVL").is_some() {
        return Ok(BTreeMap::new());
    }
    let shell = env.get("SHELL").filter(|s| !s.is_empty());
    let shell = shell.unwrap_or("/bin/zsh");
    ask(shell, WITHIN)
        .map(|found| pick(env, &found))
        .ok_or_else(|| format!("{shell} did not say its settings: no proxy or PATH taken from it"))
}

fn pick(env: &Env, shell: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let set = |k: &str| env.get(k).is_some_and(|v| !v.is_empty());
    // All of them or none: half of one proxy setting beside another helps nobody.
    let network = NETWORK_ENV
        .into_iter()
        .filter(|_| !NETWORK_ENV.iter().any(|k| set(k)));
    let sign_in = SIGN_IN.into_iter().filter(|k| !set(k));
    network
        .chain(sign_in)
        .chain(["PATH"])
        .filter_map(|k| Some((k.to_owned(), shell.get(k)?.clone())))
        .filter(|(_, v)| !v.is_empty())
        .collect()
}

/// The environment `shell` gives an interactive login: people set a proxy in either kind of file.
fn ask(shell: &str, within: Duration) -> Option<BTreeMap<String, String>> {
    let mut child = Command::new(shell)
        .args(["-lic", &format!("echo {FROM}; /usr/bin/env; echo {TO}")])
        .env("TERM", "dumb")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let out = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    // Not to the end of the output: what a profile left running keeps it open.
    std::thread::spawn(move || tx.send(read(BufReader::new(out))));
    let found = rx.recv_timeout(within).ok().flatten();
    // It has said all it was asked for, or takes too long.
    let _ = child.kill();
    let _ = child.wait();
    found
}

fn read(out: impl std::io::BufRead) -> Option<BTreeMap<String, String>> {
    let mut lines = out
        .split(b'\n')
        .map_while(Result::ok)
        .map(|l| String::from_utf8_lossy(&l).into_owned())
        .skip_while(|l| l != FROM)
        .skip(1);
    let mut found = BTreeMap::new();
    loop {
        let line = lines.next()?;
        if line == TO {
            return Some(found);
        }
        if let Some((k, v)) = line.split_once('=') {
            found.insert(k.to_owned(), v.to_owned());
        }
    }
}

#[cfg(test)]
pub mod tests {
    use std::path::Path;
    use std::time::Instant;

    use super::*;

    /// A program that runs `text`. Another process writes it: a test that starts something while
    /// this one held the file open for writing would hand that on, and Linux refuses to run a file
    /// somebody still writes ("Text file busy").
    pub fn script(path: &Path, text: &str) -> String {
        let write = r#"printf '#!/bin/sh\n%s\n' "$1" > "$2" && chmod 755 "$2""#;
        let done = Command::new("/bin/sh")
            .args(["-c", write, "sh", text])
            .arg(path)
            .status();
        assert!(done.unwrap().success());
        path.display().to_string()
    }

    /// A login shell with this profile.
    fn shell(dir: &tempfile::TempDir, profile: &str) -> String {
        script(
            &dir.path().join("shell"),
            &format!("{profile}\neval \"$2\""),
        )
    }

    #[test]
    fn an_app_from_the_dock_gets_the_proxy_of_the_shell() {
        let d = tempfile::tempdir().unwrap();
        let sh = shell(
            &d,
            "echo HTTPS_PROXY=printed\nexport HTTPS_PROXY=http://u:p@proxy:1 PATH=/mine:$PATH CLAUDE_CONFIG_DIR=/c GH_TOKEN=t SSH_AUTH_SOCK=/new SECRET=x",
        );
        let env = |more: &[(&str, &str)]| {
            let own = [
                ("SHELL", sh.as_str()),
                ("PATH", "/usr/bin"),
                ("SSH_AUTH_SOCK", "/keys"),
            ];
            Env::from_pairs(own.into_iter().chain(more.iter().copied()))
        };
        let got = missing(&env(&[])).unwrap();
        assert_eq!(got["HTTPS_PROXY"], "http://u:p@proxy:1");
        assert!(got["PATH"].starts_with("/mine:"));
        assert_eq!(got["CLAUDE_CONFIG_DIR"], "/c");
        assert_eq!(got["GH_TOKEN"], "t");
        assert!(!got.contains_key("SSH_AUTH_SOCK"), "the app has one");
        assert!(!got.contains_key("SECRET"), "only what is needed");

        let own = missing(&env(&[
            ("https_proxy", "http://q:2"),
            ("CLAUDE_CONFIG_DIR", "/d"),
            ("GH_TOKEN", "own"),
        ]));
        let own = own.unwrap();
        assert!(own.contains_key("PATH"));
        for k in ["HTTPS_PROXY", "CLAUDE_CONFIG_DIR", "GH_TOKEN"] {
            assert!(!own.contains_key(k), "{k}: the app has its own");
        }
        assert!(missing(&env(&[("SHLVL", "1")])).unwrap().is_empty());
    }

    #[test]
    fn a_profile_that_hangs_or_leaves_something_running_does_not_hold_the_start() {
        let d = tempfile::tempdir().unwrap();
        let began = Instant::now();
        let left = shell(&d, "sleep 20 &\nexport HTTP_PROXY=http://p:1");
        assert_eq!(ask(&left, WITHIN).unwrap()["HTTP_PROXY"], "http://p:1");
        let hangs = shell(&d, "exec sleep 20");
        assert_eq!(ask(&hangs, Duration::from_millis(300)), None);
        assert_eq!(ask("/nowhere/sh", WITHIN), None);
        assert!(began.elapsed() < Duration::from_secs(8));
        let env = Env::from_pairs([("SHELL", "/nowhere/sh")]);
        assert!(missing(&env).unwrap_err().contains("/nowhere/sh"));
    }
}
