//! Quoll's hooks in a Codex run. Codex runs a hook only after a person trusted it, by its hash, or
//! with `--dangerously-bypass-hook-trust`, which would also run whatever hooks the repository
//! brings. So the run's own configuration carries the hashes of exactly these hooks (measured with
//! Codex 0.180.0: a wrong hash means that the hook silently does not run).

use std::fmt::Write as _;

use serde_json::json;
use sha2::{Digest as _, Sha256};

use super::toml::{array, string, table};
use crate::claude_code::settings::{PERMISSION_HOOK_TIMEOUT_S, shell_quote};

/// Codex's own upper limit for the two that run while it goes away.
const LAST_WORDS_S: u64 = 3;
/// `capi hook` gives up after 1 s and spools; this is only a backstop.
const HOOK_TIMEOUT_S: u64 = 5;

struct Hook {
    event: &'static str,
    /// The event's name in trust keys and hashes.
    key: &'static str,
    command: String,
    timeout: u64,
}

impl Hook {
    /// As Codex hashes it: the event and its one handler, keys sorted, no spaces.
    fn trusted_hash(&self) -> String {
        let of = json!({
            "event_name": self.key,
            "hooks": [{
                "async": false,
                "command": self.command,
                "timeout": self.timeout,
                "type": "command",
            }],
        });
        let mut out = String::from("sha256:");
        for b in Sha256::digest(of.to_string().as_bytes()) {
            let _ = write!(out, "{b:02x}");
        }
        out
    }
}

/// `asks`: a command that needs approval waits for the person's answer in Quoll. `deny_file`: the
/// rules of the commands that are always refused.
fn hooks(cap_path: &str, asks: bool, deny_file: Option<&str>) -> Vec<Hook> {
    let cap = shell_quote(cap_path);
    let tell = |event: &'static str, key: &'static str, timeout: u64| Hook {
        event,
        key,
        command: format!("{cap} hook {event}"),
        timeout,
    };
    let mut out = vec![
        tell("SessionStart", "session_start", HOOK_TIMEOUT_S),
        tell("UserPromptSubmit", "user_prompt_submit", HOOK_TIMEOUT_S),
        tell("PostToolUse", "post_tool_use", HOOK_TIMEOUT_S),
        // Tokens, and the errors that end a turn without `Stop`.
        tell("PostModelRequest", "post_model_request", HOOK_TIMEOUT_S),
        tell("Stop", "stop", HOOK_TIMEOUT_S),
        tell("Interrupt", "interrupt", LAST_WORDS_S),
        tell("SessionEnd", "session_end", LAST_WORDS_S),
    ];
    if asks {
        out.push(tell(
            "PermissionRequest",
            "permission_request",
            PERMISSION_HOOK_TIMEOUT_S,
        ));
    }
    if let Some(file) = deny_file {
        out.push(Hook {
            event: "PreToolUse",
            key: "pre_tool_use",
            command: format!("{cap} hook PreToolUse --refuse {}", shell_quote(file)),
            timeout: HOOK_TIMEOUT_S,
        });
    }
    out
}

/// The `-c` values that add the hooks and trust them.
#[must_use]
pub fn config(cap_path: &str, asks: bool, deny_file: Option<&str>) -> Vec<String> {
    let hooks = hooks(cap_path, asks, deny_file);
    let mut out: Vec<String> = hooks
        .iter()
        .map(|h| {
            let handler = table([
                ("type", string("command")),
                ("command", string(&h.command)),
                ("timeout", h.timeout.to_string()),
            ]);
            let group = table([("hooks", array([handler]))]);
            format!("hooks.{}={}", h.event, array([group]))
        })
        .collect();
    let trust = hooks.iter().map(|h| {
        // Where Codex says that hooks given with `-c` come from.
        let key = format!("/<session-flags>/config.toml:{}:0:0", h.key);
        let hash = table([("trusted_hash", string(&h.trusted_hash()))]);
        (key, hash)
    });
    out.push(format!("hooks.state={}", table(trust)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hook_is_trusted_by_the_hash_codex_makes() {
        // From `hooks/list` of Codex 0.180.0's app-server.
        let h = Hook {
            event: "PreToolUse",
            key: "pre_tool_use",
            command: "/tmp/spike/bin/hook.sh PreToolUse".into(),
            timeout: 60,
        };
        assert_eq!(
            h.trusted_hash(),
            "sha256:dadfc110909de950e33358a824caa303ff6d0753b614d480d100e8798104f8c9"
        );
    }

    #[test]
    fn only_a_run_that_asks_the_person_waits_for_an_approval() {
        let has = |asks, deny, what: &str| config("/q/capi", asks, deny).join("\n").contains(what);
        assert!(!has(false, None, "PermissionRequest"));
        assert!(has(true, None, "PermissionRequest"));
        assert!(!has(true, None, "PreToolUse"));
        assert!(has(false, Some("/r/deny.json"), "--refuse '/r/deny.json'"));
    }
}
