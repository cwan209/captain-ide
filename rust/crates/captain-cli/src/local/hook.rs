//! `capi hook <event>`: the command every Claude hook runs (TECH_DESIGN §8.2). Reads the payload
//! from stdin and delivers it as `run.signal`. It must be fast and never fail the agent: 1 s budget,
//! and when the daemon is unreachable (restarting, upgrading) the signal goes to the spool and is
//! replayed on startup (§7.2). Exit code is always 0 and nothing is printed, because some hooks'
//! stdout becomes part of the agent's context; the exceptions are a permission decision the person
//! made in Captain, which `PermissionRequest` prints in the agent's format, `PreToolUse`'s ask for
//! commands leaving the sandbox, and `statusline`, which prints the user's own status line.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use captain_client::{ClientOptions, Connection, Credential, Env};
use captain_protocol::{CaptainError, ErrorCode, HOOK_CLAUDE_PID};
use serde_json::{Value, json};

use crate::app::Ctx;
use crate::args::GlobalOpts;

use super::hook_mcp::Rest;

pub(super) const BUDGET: Duration = Duration::from_secs(1);
/// The command waits for this one, so a daemon that hangs may cost it no more.
pub(super) const NOTE_BUDGET: Duration = Duration::from_millis(200);
/// The daemon looks at the PR on GitHub first. Below the hook's timeout: past that the command runs.
pub(super) const POST_BUDGET: Duration = Duration::from_secs(40);
/// Words on GitHub cannot be taken back, so no answer is a no.
const NOT_NOW: &str = r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"Not run: Quoll does not answer, and it has to see first what is written on GitHub. Try this once more in a minute; if it still fails, go on without it and say so in your evidence."}}"#;
/// `PermissionRequest` waits for the person's decision in Captain (§8.2). The daemon gives up first
/// (24 h less a minute); this only bounds a daemon that hangs. Below the 24 h hook timeout in the
/// per-run settings, so Claude never sees our hook as failed.
pub(super) const APPROVAL_BUDGET: Duration = Duration::from_secs(24 * 60 * 60 - 10);

#[derive(Debug, Clone)]
pub(super) struct HookEnv {
    pub(super) run_id: Option<String>,
    pub(super) token: Option<String>,
    socket: PathBuf,
    spool_dir: PathBuf,
    record_dir: Option<PathBuf>,
    pub(super) home: PathBuf,
    build_hash: String,
}

pub(super) fn hook_env(env: &Env) -> HookEnv {
    let non_empty = |k: &str| env.get(k).filter(|v| !v.is_empty()).map(str::to_owned);
    let home = env
        .get("HOME")
        .map_or_else(|| PathBuf::from("/"), PathBuf::from);
    // Unlike other commands, hooks ignore CAPTAIN_DEV: the daemon always sets CAPTAIN_HOME for runs.
    let captain_home =
        non_empty("CAPTAIN_HOME").map_or_else(|| home.join(".captain"), PathBuf::from);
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
    if args.first().is_some_and(|a| a == "--gemini") {
        super::hook_gemini::run(&args[1..], ctx);
        return Ok(0);
    }
    let event = args.first().cloned();
    let env = hook_env(&ctx.env);
    let at = now_iso();
    let raw = read_stdin(BUDGET);
    let mut payload: Value =
        serde_json::from_str(&raw).unwrap_or_else(|_| Value::String(raw.clone()));
    let (Some(event), Some(run_id), Some(token)) = (event, env.run_id.clone(), env.token.clone())
    else {
        return Ok(0);
    };

    if event == "SessionStart"
        && args.get(1).is_some_and(|a| a == "--path")
        && let Some(dir) = args.get(2)
        && let Some(file) = ctx.env.get("CLAUDE_ENV_FILE").filter(|f| !f.is_empty())
    {
        let _ = append_line(std::path::Path::new(file), &path_line(dir));
    }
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
    // Claude tells every hook which process runs it. A Claude it started itself has this run's id too.
    if let Some(pid) = ctx
        .env
        .get("CLAUDE_PID")
        .and_then(|p| p.parse::<i32>().ok())
        && let Some(o) = payload.as_object_mut()
    {
        o.insert(HOOK_CLAUDE_PID.to_owned(), json!(pid));
    }
    if event == "PreToolUse" {
        // The daemon says first whether the words of such a command may go out.
        let posts = may_post(args, &payload);
        if posts {
            let said = deliver_signal(
                &env,
                run_id.clone(),
                token.clone(),
                &event,
                &payload,
                &at,
                POST_BUDGET,
            );
            let no = match said {
                Delivery::Delivered(reply) => reply,
                Delivery::Refused => None,
                Delivery::Unreachable => Some(NOT_NOW.to_owned()),
            };
            if let Some(no) = no {
                let _ = ctx.out.write_all(no.as_bytes());
                return Ok(0);
            }
        }
        if args.get(1).is_some_and(|a| a == "--refuse") {
            let file = args.get(2).map_or("", String::as_str);
            if let Some(no) = super::hook_refuse::output(&payload, file) {
                // It never starts, so nothing would say that it is over.
                let _ = ctx.out.write_all(no.as_bytes());
                return Ok(0);
            }
        }
        let claudes = args
            .get(1)
            .is_none_or(|a| a == "--starts" || a == "--sandbox-locked");
        if claudes && let Some(no) = super::hook_verdict::output(&payload) {
            let _ = ctx.out.write_all(no.as_bytes());
            return Ok(0);
        }
        pre_tool_use(args, &payload, ctx);
        // The hook every command passes also says that it starts: tests may take minutes, and the
        // daemon hears of a call only once it is over. Lost, it is not worth a replay.
        if !posts && sees_every_command(args) {
            deliver_signal(&env, run_id, token, &event, &payload, &at, NOTE_BUDGET);
        }
        return Ok(0);
    }
    let waits = event == "PermissionRequest";
    let budget = if waits { APPROVAL_BUDGET } else { BUDGET };
    let delivery = deliver_signal(&env, run_id.clone(), token, &event, &payload, &at, budget);
    match delivery {
        Delivery::Delivered(Some(reply)) => {
            let _ = ctx.out.write_all(reply.as_bytes());
        }
        // A request nobody can answer any more is not worth replaying: the agent has already shown
        // its own dialog, and a replayed ask would wait on a decision no hook can carry.
        Delivery::Unreachable if !waits => spool(&env, &run_id, &event, &payload, &at),
        _ => {}
    }
    Ok(0)
}

/// Keeps a signal for the daemon's next start.
pub(super) fn spool(env: &HookEnv, run_id: &str, event: &str, payload: &Value, at: &str) {
    let line = json!({"runId": run_id, "event": event, "payload": payload, "at": at});
    let _ = append_line(
        &env.spool_dir.join(format!("{run_id}.jsonl")),
        &line.to_string(),
    );
}

/// The hook that every command passes, and not one for other tools.
fn sees_every_command(args: &[String]) -> bool {
    args.get(1)
        .is_none_or(|a| ["--sandbox-locked", "--starts", "--refuse"].contains(&a.as_str()))
}

fn may_post(args: &[String], payload: &Value) -> bool {
    let command = payload
        .pointer("/tool_input/command")
        .and_then(Value::as_str);
    sees_every_command(args) && command.is_some_and(writes_on_github)
}

/// Whether a command may write on a PR or an issue on GitHub. A rough look: the daemon reads it.
pub(super) fn writes_on_github(command: &str) -> bool {
    let has = |words: &[&str]| words.iter().any(|w| command.contains(w));
    has(&["gh", "github"]) && has(&["comment", "review", "repl", "graphql"])
}

/// Prints what the check named in `args` decides about a call, if anything.
fn pre_tool_use(args: &[String], payload: &Value, ctx: &mut Ctx<'_>) {
    if args
        .get(1)
        .is_some_and(|a| a == "--starts" || a == "--refuse")
    {
        return;
    }
    if args.get(1).is_some_and(|a| a == "--user-mcp") {
        let own: Vec<&str> = args
            .get(2)
            .map(|s| s.split(',').filter(|n| !n.is_empty()).collect())
            .unwrap_or_default();
        if let Some(out) = super::hook_mcp::output(payload, Rest::Refused { own: &own }) {
            let _ = ctx.out.write_all(out.as_bytes());
        }
        return;
    }
    if args.get(1).is_some_and(|a| a == "--mcp-reads") {
        if let Some(out) = super::hook_mcp::output(payload, Rest::Claude) {
            let _ = ctx.out.write_all(out.as_bytes());
        }
        return;
    }
    if args.get(1).is_some_and(|a| a == "--plain-bash") {
        if let Some(out) = super::hook_bash::output(payload) {
            let _ = ctx.out.write_all(out.as_bytes());
        }
        return;
    }
    if args.get(1).is_some_and(|a| a == "--writes-only") {
        let dir = args.get(2).map_or("", String::as_str);
        if let Some(out) = super::hook_writes::output(payload, dir) {
            let _ = ctx.out.write_all(out.as_bytes());
        }
        return;
    }
    if args.get(1).is_some_and(|a| a == "--keep-out") {
        let at = |i: usize| args.get(i).map_or("", String::as_str);
        if let Some(out) = super::hook_keep_out::output(
            payload,
            at(2),
            at(3),
            ctx.env.get("CLAUDE_CODE_TMPDIR"),
            args.get(4..).unwrap_or_default(),
        ) {
            let _ = ctx.out.write_all(out.as_bytes());
        }
        return;
    }
    let locked = args.get(1).is_some_and(|a| a == "--sandbox-locked");
    if let Some(out) = pre_tool_use_output(payload, locked) {
        let _ = ctx.out.write_all(out.as_bytes());
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Delivery {
    Delivered(Option<String>),
    Unreachable,
    Refused,
}

/// hello + one `run.signal` on a fresh connection, inside `budget`.
pub(super) fn deliver_signal(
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
pub(super) fn read_stdin(limit: Duration) -> String {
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

/// Shell that lets the agent's commands find `capi`. Claude runs it before each of them, after the
/// person's own settings and shell files: a `PATH` in the `env` of `~/.claude/settings.json` takes
/// the place of the one Captain gave (exploratory I90, 12/23). At the end, and only when missing:
/// which of the person's programs comes first is theirs to say.
fn path_line(dir: &str) -> String {
    let dir = dir.replace('\'', "'\\''");
    format!("case \":$PATH:\" in *:'{dir}':*) ;; *) export PATH=\"$PATH\":'{dir}' ;; esac")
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
/// A sandboxed command that names extra hosts (`allowed_domains`) is left to the permission mode
/// (auto: the classifier, like `WebFetch`). Asking is no use: once a hook decides, Claude runs the
/// call but its proxy keeps the hosts closed (Mac mini 12/20, 5 ways tried, always 403). A
/// `locked` run (no escape: leaders, verifiers, trial variants) has them refused.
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

/// `2026-12-18T07:50:11.123Z`, as JS `toISOString`.
pub(super) fn now_iso() -> String {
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
    fn capi_is_found_whatever_path_the_person_set() {
        let run = |path: &str| {
            let script = format!("{}; printf %s \"$PATH\"", path_line("/o'b x/bin"));
            let out = Command::new("/bin/sh")
                .args(["-c", &script])
                .env("PATH", path)
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        assert_eq!(run("/usr/bin:/bin"), "/usr/bin:/bin:/o'b x/bin");
        assert_eq!(run("/o'b x/bin:/bin"), "/o'b x/bin:/bin");
    }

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
    fn extra_hosts_are_left_to_claude_or_refused_when_locked() {
        let p = json!({"tool_name": "Bash", "tool_input": {"command": "curl -sI https://pypi.org", "allowed_domains": ["pypi.org"]}});
        assert!(pre_tool_use_output(&p, false).is_none());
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
