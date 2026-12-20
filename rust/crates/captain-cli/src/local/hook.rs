//! `capi hook <event>`: the command every Claude hook runs (TECH_DESIGN §8.2). Reads the payload
//! from stdin and delivers it as `run.signal`. It must be fast and never fail the agent: 1 s budget,
//! and when the daemon is unreachable (restarting, upgrading) the signal goes to the spool and is
//! replayed on startup (§7.2). Exit code is always 0 and nothing is printed, because some hooks'
//! stdout becomes part of the agent's context; the exceptions are a permission decision the person
//! made in Captain, which `PermissionRequest` prints in the agent's format, `PreToolUse`'s ask for
//! commands leaving the sandbox, and `statusline`, which prints the user's own status line.
//! Same behaviour as `packages/cli/src/local/hook.ts`.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use captain_client::{ClientOptions, Connection, Credential, Env};
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use crate::app::Ctx;
use crate::args::GlobalOpts;

const BUDGET: Duration = Duration::from_secs(1);
/// `PermissionRequest` waits for the person's decision in Captain (§8.2). The daemon gives up first
/// (24 h less a minute); this only bounds a daemon that hangs. Below the 24 h hook timeout in the
/// per-run settings, so Claude never sees our hook as failed.
const APPROVAL_BUDGET: Duration = Duration::from_secs(24 * 60 * 60 - 10);

#[derive(Debug, Clone)]
struct HookEnv {
    run_id: Option<String>,
    token: Option<String>,
    socket: PathBuf,
    spool_dir: PathBuf,
    record_dir: Option<PathBuf>,
    home: PathBuf,
    build_hash: String,
}

fn hook_env(env: &Env) -> HookEnv {
    let non_empty = |k: &str| env.get(k).filter(|v| !v.is_empty()).map(str::to_owned);
    let home = env
        .get("HOME")
        .map_or_else(|| PathBuf::from("/"), PathBuf::from);
    // Unlike other commands, hooks ignore CAPTAIN_DEV: the daemon always sets CAPTAIN_HOME for runs.
    let captain_home = env
        .get("CAPTAIN_HOME")
        .map_or_else(|| home.join(".captain"), PathBuf::from);
    HookEnv {
        run_id: non_empty("CAPTAIN_RUN_ID"),
        token: non_empty("CAPTAIN_RUN_TOKEN"),
        socket: env
            .get("CAPTAIN_SOCK")
            .map_or_else(|| captain_home.join("captaind.sock"), PathBuf::from),
        spool_dir: captain_home.join("spool"),
        record_dir: (env.get("CAPTAIN_RECORD_FIXTURES") == Some("1"))
            .then(|| captain_home.join("fixtures")),
        home,
        build_hash: env.build_hash(),
    }
}

pub fn run(args: &[String], ctx: &mut Ctx<'_>, _g: &GlobalOpts) -> Result<i32, CaptainError> {
    let event = args.first().cloned();
    let env = hook_env(&ctx.env);
    let at = now_iso();
    let raw = read_stdin(BUDGET);
    let payload: Value = serde_json::from_str(&raw).unwrap_or_else(|_| Value::String(raw.clone()));
    let (Some(event), Some(run_id), Some(token)) = (event, env.run_id.clone(), env.token.clone())
    else {
        return Ok(0);
    };

    if event == "statusline"
        && let Some(cmd) = user_status_line(&env.home)
    {
        let _ = ctx
            .out
            .write_all(run_user_status_line(&cmd, &raw, BUDGET).as_bytes());
    }
    if let Some(dir) = &env.record_dir {
        let _ = append_line(&dir.join(format!("{event}.jsonl")), &payload.to_string());
    }
    if event == "PreToolUse" {
        let locked = args.get(1).is_some_and(|a| a == "--sandbox-locked");
        if let Some(out) = pre_tool_use_output(&payload, locked) {
            let _ = ctx.out.write_all(out.as_bytes());
        }
        return Ok(0);
    }
    let waits = event == "PermissionRequest";
    let budget = if waits { APPROVAL_BUDGET } else { BUDGET };
    let delivery = deliver_signal(&env, run_id.clone(), token, &event, &payload, &at, budget);
    match delivery {
        Delivery::Delivered(Some(reply)) => {
            let reply = if waits {
                with_hosts_opened(&reply, &payload)
            } else {
                reply
            };
            let _ = ctx.out.write_all(reply.as_bytes());
        }
        // A request nobody can answer any more is not worth replaying: the agent has already shown
        // its own dialog, and a replayed ask would wait on a decision no hook can carry.
        Delivery::Unreachable if !waits => {
            let line = json!({"runId": run_id, "event": event, "payload": payload, "at": at});
            let _ = fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&env.spool_dir);
            let _ = append_line(
                &env.spool_dir.join(format!("{run_id}.jsonl")),
                &line.to_string(),
            );
        }
        _ => {}
    }
    Ok(0)
}

#[derive(Debug, PartialEq, Eq)]
enum Delivery {
    Delivered(Option<String>),
    Unreachable,
    Refused,
}

/// hello + one `run.signal` on a fresh connection, inside `budget`.
fn deliver_signal(
    env: &HookEnv,
    run_id: String,
    token: String,
    event: &str,
    payload: &Value,
    at: &str,
    budget: Duration,
) -> Delivery {
    let opts = ClientOptions {
        socket_path: env.socket.clone(),
        build_hash: env.build_hash.clone(),
        client_version: captain_protocol::PROTOCOL_VERSION.to_owned(),
        client_kind: "hook",
        credential: Some(Credential::Run { run_id, token }),
        connect_timeout: budget.min(BUDGET),
    };
    let params = json!({"event": event, "payload": payload, "at": at});
    let (tx, rx) = mpsc::channel();
    // The connection may hang inside the daemon; the budget is enforced from outside.
    let spawned = thread::Builder::new().name("hook".into()).spawn(move || {
        let r = Connection::connect(&opts).and_then(|c| {
            c.call(
                "run.signal",
                &params,
                &captain_client::CallOptions::default(),
            )
        });
        let _ = tx.send(r);
    });
    if spawned.is_err() {
        return Delivery::Unreachable;
    }
    match rx.recv_timeout(budget) {
        Ok(Ok(result)) => Delivery::Delivered(
            result
                .get("reply")
                .and_then(Value::as_str)
                .map(str::to_owned),
        ),
        // A daemon that is up but rejects us (bad token, version) won't accept a replay either.
        Ok(Err(e)) if e.code() != ErrorCode::DaemonUnavailable => Delivery::Refused,
        Ok(Err(_)) | Err(_) => Delivery::Unreachable,
    }
}

/// Whatever arrives on stdin within `limit` (hooks never block the agent on a silent pipe).
fn read_stdin(limit: Duration) -> String {
    let (tx, rx) = mpsc::channel();
    let _ = thread::Builder::new().name("stdin".into()).spawn(move || {
        let mut buf = Vec::new();
        let _ = std::io::stdin().read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    rx.recv_timeout(limit)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

/// One write per line to an `O_APPEND` file: small appends don't interleave between hooks.
fn append_line(path: &std::path::Path, line: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(format!("{line}\n").as_bytes())
}

/// The user's own statusLine command from `~/.claude/settings.json`, if any (read-only).
fn user_status_line(home: &std::path::Path) -> Option<String> {
    let text = fs::read_to_string(home.join(".claude").join("settings.json")).ok()?;
    let settings: Value = serde_json::from_str(&text).ok()?;
    let cmd = settings.get("statusLine")?.get("command")?.as_str()?;
    (!cmd.is_empty() && !cmd.contains(" hook statusline")).then(|| cmd.to_owned())
}

fn run_user_status_line(cmd: &str, input: &str, limit: Duration) -> String {
    let Ok(mut child) = Command::new("/bin/sh")
        .args(["-c", cmd])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return String::new();
    };
    if let Some(mut stdin) = child.stdin.take() {
        let input = input.to_owned();
        let _ = thread::Builder::new().spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
    }
    let (tx, rx) = mpsc::channel();
    let stdout = child.stdout.take();
    let _ = thread::Builder::new().spawn(move || {
        let mut out = String::new();
        if let Some(mut s) = stdout {
            let _ = s.read_to_string(&mut out);
        }
        let _ = tx.send(out);
    });
    let out = rx.recv_timeout(limit).unwrap_or_default();
    let _ = child.kill();
    let _ = child.wait();
    out
}

/// `PreToolUse` for Bash: only a command Claude wants to run outside the sandbox matters. Agents'
/// Bash is allowed by a rule that would approve that too, so it is turned into an ask: Claude then
/// runs its permission flow, whose `PermissionRequest` hook puts it in Needs you (Luke 12/16: "don't
/// just fail, ask me"). Deciding here as well asked the person twice (PR 120 round 2).
/// A sandboxed command that names extra hosts (`allowed_domains`) opens the network the same way:
/// it asks too, and a `locked` run (no escape: leaders, verifiers, trial variants) is refused.
/// Its own `dangerouslyDisableSandbox` needs nothing here: its sandbox already refuses that.
fn pre_tool_use_output(payload: &Value, locked: bool) -> Option<String> {
    if payload.get("tool_name").and_then(Value::as_str) != Some("Bash") {
        return None;
    }
    let input = payload.get("tool_input");
    let hosts = !extra_hosts(payload).is_empty();
    let outside =
        input.and_then(|i| i.get("dangerouslyDisableSandbox")) == Some(&Value::Bool(true));
    let (decision, reason) = if locked {
        if !hosts {
            return None;
        }
        (
            "deny",
            "This run stays in its sandbox: no extra network hosts.",
        )
    } else if outside {
        ("ask", "Runs outside the sandbox: the person decides.")
    } else if hosts {
        (
            "ask",
            "Opens network hosts the sandbox blocks: the person decides.",
        )
    } else {
        return None;
    };
    Some(
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": decision,
            "permissionDecisionReason": reason,
        }})
        .to_string(),
    )
}

/// The hosts a Bash call asks its sandbox to open (`allowed_domains`). Same reading as the
/// adapter's `extra_hosts`; the CLI may not depend on the adapters crate.
fn extra_hosts(payload: &Value) -> Vec<String> {
    if payload.get("tool_name").and_then(Value::as_str) != Some("Bash") {
        return Vec::new();
    }
    match payload
        .get("tool_input")
        .and_then(|i| i.get("allowed_domains"))
    {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .filter(|h| !h.is_empty())
            .map(str::to_owned)
            .collect(),
        Some(Value::String(h)) if !h.is_empty() => vec![h.clone()],
        _ => Vec::new(),
    }
}

/// An allow alone runs the call but leaves the sandbox proxy refusing its hosts (Mac mini 12/20:
/// still 403). Claude's own network prompt opens a host with a `WebFetch(domain:…)` rule, so the
/// person's Allow adds one for each host, for this session only.
fn with_hosts_opened(reply: &str, payload: &Value) -> String {
    let hosts = extra_hosts(payload);
    let Ok(mut v) = serde_json::from_str::<Value>(reply) else {
        return reply.to_owned();
    };
    let Some(d) = v.pointer_mut("/hookSpecificOutput/decision") else {
        return reply.to_owned();
    };
    if hosts.is_empty() || d.get("behavior").and_then(Value::as_str) != Some("allow") {
        return reply.to_owned();
    }
    let rules: Vec<Value> = hosts
        .iter()
        .map(|h| json!({"toolName": "WebFetch", "ruleContent": format!("domain:{h}")}))
        .collect();
    d["updatedPermissions"] = json!([{
        "type": "addRules",
        "rules": rules,
        "behavior": "allow",
        "destination": "session",
    }]);
    v.to_string()
}

/// `2026-12-18T07:50:11.123Z`, as JS `toISOString`.
fn now_iso() -> String {
    let d = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    iso_from_millis(d.as_millis())
}

fn iso_from_millis(ms: u128) -> String {
    let secs = ms / 1000;
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = i128::try_from(days).unwrap_or(0) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i128::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60,
        ms % 1000
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_timestamps_match_js() {
        assert_eq!(iso_from_millis(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            iso_from_millis(1_798_185_011_123),
            "2026-12-25T07:50:11.123Z"
        );
        assert_eq!(iso_from_millis(951_782_400_000), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn sandbox_escape_becomes_an_ask() {
        let p = json!({"tool_name": "Bash", "tool_input": {"command": "x", "dangerouslyDisableSandbox": true}});
        let ask = "\"permissionDecision\":\"ask\"";
        assert!(pre_tool_use_output(&p, false).unwrap().contains(ask));
        assert!(pre_tool_use_output(&p, true).is_none());
        let plain = json!({"tool_name": "Bash", "tool_input": {}});
        assert!(pre_tool_use_output(&plain, false).is_none());
        assert!(pre_tool_use_output(&plain, true).is_none());
    }

    #[test]
    fn allowing_extra_hosts_opens_them_for_the_session() {
        let p = json!({"tool_name": "Bash", "tool_input": {"command": "curl x", "allowed_domains": ["example.com"]}});
        let allow = r#"{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"}}}"#;
        let v: Value = serde_json::from_str(&with_hosts_opened(allow, &p)).unwrap();
        let up = &v["hookSpecificOutput"]["decision"]["updatedPermissions"][0];
        assert_eq!(up["type"], "addRules");
        assert_eq!(up["destination"], "session");
        assert_eq!(up["rules"][0]["toolName"], "WebFetch");
        assert_eq!(up["rules"][0]["ruleContent"], "domain:example.com");

        let deny = r#"{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"deny"}}}"#;
        assert_eq!(with_hosts_opened(deny, &p), deny);
        let plain = json!({"tool_name": "Bash", "tool_input": {"command": "ls"}});
        assert_eq!(with_hosts_opened(allow, &plain), allow);
    }

    #[test]
    fn extra_hosts_ask_or_are_refused_when_locked() {
        let p = json!({"tool_name": "Bash", "tool_input": {"command": "curl -sI https://pypi.org", "allowed_domains": ["pypi.org"]}});
        assert!(
            pre_tool_use_output(&p, false)
                .unwrap()
                .contains("\"permissionDecision\":\"ask\"")
        );
        assert!(
            pre_tool_use_output(&p, true)
                .unwrap()
                .contains("\"permissionDecision\":\"deny\"")
        );
    }

    #[test]
    fn unreachable_daemon_is_reported_within_budget() {
        let env = hook_env(&Env::from_pairs([("CAPTAIN_HOME", "/nonexistent-captain")]));
        let d = deliver_signal(
            &env,
            "r_0123456789abcdef0123456789abcdef".into(),
            "t".repeat(20),
            "Stop",
            &Value::Null,
            "x",
            BUDGET,
        );
        assert_eq!(d, Delivery::Unreachable);
    }
}
