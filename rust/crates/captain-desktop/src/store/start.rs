//! Starting captaind when the app opens and nothing answers: the same way a person would, with
//! `capi daemon start` (the launchd agent that install.sh set up), so the daemon outlives the app and
//! keeps one owner (launchd). Once per app run; `CAPTAIN_DESKTOP_NO_START=1` turns it off.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use captain_client::Env;
use captain_protocol::{CaptainError, ErrorCode};

/// Which `capi` to run: `$CAPTAIN_CAPI`, else the one installed next to this app's binary, else
/// whatever `capi` is on PATH.
#[must_use]
pub fn capi_path(env: &Env, own_exe: Option<&Path>) -> PathBuf {
    if let Some(p) = env.get("CAPTAIN_CAPI").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    own_exe
        .and_then(Path::parent)
        .map(|dir| dir.join("capi"))
        .filter(|p| p.is_file())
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

/// Runs `capi daemon start` and waits for it (launchctl returns quickly). Returns what to show
/// when it did not work.
pub fn start_daemon(env: &Env) -> Result<(), String> {
    let exe = std::env::current_exe().ok();
    let capi = capi_path(env, exe.as_deref());
    let out = Command::new(&capi)
        .args(["daemon", "start"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("无法运行 {}：{e}", capi.display()))?;
    if out.status.success() {
        Ok(())
    } else {
        let said = String::from_utf8_lossy(&out.stdout);
        let said = said.lines().next().unwrap_or("").trim();
        Err(format!("capi daemon start 失败：{said}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    }
}
