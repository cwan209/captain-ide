//! `capi hook --gemini <event>`: the hooks of Gemini's terminal program, `agy` (1.6.4). It hands
//! them on in the shape of Claude's, which everything behind it reads, and decides here what each
//! tool call needs: `agy` has no judge of its own, and what no hook decides it asks in its terminal,
//! where nobody looks.

use std::fs;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Component, Path, PathBuf};

use captain_protocol::gemini_call::{Call, call};
use serde_json::{Value, json};

use super::hook::{
    APPROVAL_BUDGET, BUDGET, Delivery, HookEnv, NOTE_BUDGET, POST_BUDGET, deliver_signal, hook_env,
    now_iso, read_stdin, spool, writes_on_github,
};
use super::hook_own::only_tells_quoll;
use super::hook_refuse::refused_by;
use crate::app::Ctx;

/// How much of the session's log a hook reads. The daemon counts each entry once, so what a hook
/// misses the one before has told.
const TAIL: u64 = 256 * 1024;

const EXITED: &str = "exited with code ";

/// Tools that are refused, and what to do instead. `run_workflow` runs a script outside the
/// sandbox, though it is given no other way out.
const REFUSED: [(&str, &str); 4] = [
    (
        "ask_question",
        "Nobody sees this question. Ask with `capi ask create`.",
    ),
    (
        "run_workflow",
        "Quoll allows no workflows: they run outside the sandbox. Use run_command.",
    ),
    ("swarm", "Quoll gives out the work: do this task yourself."),
    (
        "schedule",
        "Quoll allows no timers of an agent's own: wait for the command, or end your turn.",
    ),
];

/// Tools that stay inside the session, or only look something up.
const HARMLESS: [&str; 9] = [
    "Read",
    "WebFetch",
    "WebSearch",
    "define_subagent",
    "invoke_subagent",
    "manage_subagents",
    "manage_task",
    "send_message",
    "update_steps",
];

/// `gemini-rules.json` of the run (`captain_adapters::gemini::hooks::Rules`).
#[derive(Debug, Default, serde::Deserialize)]
struct Rules {
    deny: Vec<String>,
    writes: Vec<PathBuf>,
    closed: Vec<PathBuf>,
    asks: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Runs,
    Refused(String),
    /// Only with the person's yes.
    Beyond,
}

/// Where a path leads, its links followed as far as it exists.
fn real(path: &Path) -> PathBuf {
    path.canonicalize()
        .unwrap_or_else(|_| match (path.parent(), path.file_name()) {
            (Some(dir), Some(name)) => real(dir).join(name),
            _ => path.to_owned(),
        })
}

fn may_write(file: &str, rules: &Rules, own: Option<&str>) -> bool {
    let path = Path::new(file);
    // `..` behind a folder that does not exist leads nowhere that can be checked.
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return false;
    }
    let path = real(path);
    let within = |dir: &Path| path.starts_with(real(dir));
    // Its log lies there too, which the daemon believes.
    let note =
        |dir: &str| within(Path::new(dir)) && !within(&Path::new(dir).join(".system_generated"));
    let open = rules.writes.iter().any(|d| within(d)) || own.is_some_and(note);
    open && !rules.closed.iter().any(|d| within(d))
}

/// `own`: the folder `agy` keeps for the session's notes.
fn verdict(call: &Call, rules: Option<&Rules>, own: Option<&str>) -> Verdict {
    let Some(rules) = rules else {
        // They are what keeps the agent from merging or force-pushing.
        let why = "Quoll cannot read this run's rules, so nothing runs. Tell the person.";
        return Verdict::Refused(why.to_owned());
    };
    if let Some((_, why)) = REFUSED.iter().find(|(n, _)| *n == call.name) {
        return Verdict::Refused((*why).to_owned());
    }
    let text = |key: &str| call.input.get(key).and_then(Value::as_str);
    let runs = match call.name.as_str() {
        "Bash" => {
            let Some(command) = text("command") else {
                return Verdict::Beyond;
            };
            if let Some(rule) = refused_by(command, &rules.deny) {
                return Verdict::Refused(format!(
                    "Quoll never lets an agent run this ({rule}). Do not try it another way; if the task needs it, say so."
                ));
            }
            call.input.get("dangerouslyDisableSandbox") != Some(&json!(true))
                || only_tells_quoll(command)
        }
        "Write" | "Edit" => text("file_path").is_some_and(|f| may_write(f, rules, own)),
        name => HARMLESS.contains(&name),
    };
    if runs {
        Verdict::Runs
    } else if rules.asks {
        Verdict::Beyond
    } else {
        Verdict::Refused("This run stays in its sandbox and its own directory.".to_owned())
    }
}

/// The messages and answers at the end of the session's log. Of an answer only what it used: its
/// words can be long, and no hook but `Stop` needs them.
fn tail(path: &str) -> Vec<Value> {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = fs::File::open(path)?;
        let from = file.metadata()?.len().saturating_sub(TAIL);
        file.seek(SeekFrom::Start(from))?;
        let mut bytes = Vec::new();
        file.take(TAIL).read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let bytes = read().unwrap_or_default();
    String::from_utf8_lossy(&bytes)
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|e| e["type"] == "USER_INPUT" || e["type"] == "PLANNER_RESPONSE")
        .collect()
}

/// The payload as the daemon gets it, and the event it is.
fn told(event: &str, raw: &Value) -> (String, Value) {
    let mut log = raw["transcriptPath"].as_str().map_or_else(Vec::new, tail);
    let mut out = json!({ "session_id": raw["conversationId"], "cwd": raw["cwd"] });
    if raw["conversationId"] != raw["rootConversationId"] {
        out["agent_id"] = raw["conversationId"].clone();
    }
    let mut event = event.to_owned();
    if let Some(c) = call(&raw["toolCall"]) {
        out["tool_name"] = json!(c.name);
        out["tool_input"] = c.input;
        out["tool_use_id"] = raw["toolCall"]["id"].clone();
    }
    if event == "PostToolUse" {
        let result = raw["result"].as_str().unwrap_or_default();
        let error = raw["error"].as_str().unwrap_or_default();
        let ran = out["tool_name"] == "Bash";
        // What the command printed could say so too.
        let head = result.split("Command output:").next().unwrap_or_default();
        let passed = error.is_empty() && (!ran || head.contains(&format!("{EXITED}0")));
        if passed {
            out["tool_response"] = json!({ "stdout": result });
        } else {
            "PostToolUseFailure".clone_into(&mut event);
            out["error"] = json!(if error.is_empty() { result } else { error });
            // Stopped before it could say how it ends.
            out["is_interrupt"] = json!(ran && !head.contains(EXITED));
        }
    }
    if event == "Stop" {
        for key in ["terminationReason", "error", "fullyIdle"] {
            out[key] = raw[key].clone();
        }
        let answers = log.iter().rev().find(|e| e["type"] == "PLANNER_RESPONSE");
        if let Some(text) = answers.and_then(|a| a["content"].as_str()) {
            out["last_assistant_message"] = json!(text);
        }
    }
    for entry in log.iter_mut().filter(|e| e["type"] == "PLANNER_RESPONSE") {
        if let Some(o) = entry.as_object_mut() {
            o.remove("content");
            o.remove("tool_calls");
        }
    }
    out["log"] = json!(log);
    (event, out)
}

struct Hook<'a> {
    env: &'a HookEnv,
    run_id: String,
    token: String,
    at: String,
}

impl Hook<'_> {
    fn tell(&self, event: &str, payload: &Value, budget: std::time::Duration) -> Delivery {
        let (run_id, token) = (self.run_id.clone(), self.token.clone());
        deliver_signal(self.env, run_id, token, event, payload, &self.at, budget)
    }

    /// What `agy` is told about a call: always something, or it asks in its own terminal.
    fn before(&self, payload: &Value, verdict: Verdict) -> String {
        let command = payload["tool_input"]["command"].as_str();
        let posts = command.is_some_and(writes_on_github);
        if posts && !matches!(verdict, Verdict::Refused(_)) {
            // The daemon says first whether the words may go out; they cannot be taken back.
            match self.tell("PreToolUse", payload, POST_BUDGET) {
                Delivery::Delivered(Some(no)) => return no,
                Delivery::Delivered(None) => {}
                Delivery::Refused | Delivery::Unreachable => {
                    return deny(
                        "Not run: Quoll does not answer, and it has to see first what is written on GitHub. Try this once more in a minute; if it still fails, go on without it and say so in your evidence.",
                    );
                }
            }
        }
        match verdict {
            Verdict::Refused(why) => deny(&why),
            Verdict::Runs => {
                // Tests may take minutes, and the daemon hears of a call only once it is over.
                if command.is_some() && !posts {
                    self.tell("PreToolUse", payload, NOTE_BUDGET);
                }
                json!({ "decision": "auto_approve" }).to_string()
            }
            Verdict::Beyond => match self.tell("PermissionRequest", payload, APPROVAL_BUDGET) {
                Delivery::Delivered(Some(said)) => said,
                _ => deny(
                    "Not run: nobody decided about it. Go on without it, or say in your evidence what is missing.",
                ),
            },
        }
    }
}

fn deny(why: &str) -> String {
    json!({ "decision": "deny", "reason": why }).to_string()
}

pub(super) fn run(args: &[String], ctx: &mut Ctx<'_>) {
    let Some(event) = args.first() else { return };
    let env = hook_env(&ctx.env);
    let at = now_iso();
    let raw: Value = serde_json::from_str(&read_stdin(BUDGET)).unwrap_or_default();
    let before = event == "PreToolUse";
    let out = if let (Some(run_id), Some(token)) = (env.run_id.clone(), env.token.clone()) {
        let hook = Hook {
            env: &env,
            run_id,
            token,
            at,
        };
        let (event, payload) = told(event, &raw);
        if before {
            let rules = args.get(1).and_then(|f| fs::read_to_string(f).ok());
            let rules = rules.and_then(|t| serde_json::from_str::<Rules>(&t).ok());
            let own = raw["artifactDirectoryPath"].as_str();
            match call(&raw["toolCall"]) {
                Some(c) => hook.before(&payload, verdict(&c, rules.as_ref(), own)),
                None => deny("Quoll cannot read this call."),
            }
        } else {
            match hook.tell(&event, &payload, BUDGET) {
                Delivery::Delivered(Some(reply)) => reply,
                Delivery::Unreachable => {
                    spool(&env, &hook.run_id, &event, &payload, &hook.at);
                    "{}".to_owned()
                }
                _ => "{}".to_owned(),
            }
        }
    } else if before {
        deny("This session is not Quoll's: its hooks belong to one of its runs.")
    } else {
        "{}".to_owned()
    };
    let _ = ctx.out.write_all(out.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(dir: &Path) -> Rules {
        Rules {
            deny: vec!["Bash(git push --force:*)".to_owned()],
            writes: vec![dir.to_owned()],
            closed: vec![dir.join(".git/hooks")],
            asks: true,
        }
    }

    fn of(name: &str, args: &Value, rules: &Rules) -> Verdict {
        let c = call(&json!({ "name": name, "args": args })).unwrap();
        verdict(&c, Some(rules), None)
    }

    #[test]
    fn what_stays_in_the_sandbox_runs_and_the_rest_is_the_persons() {
        let dir = tempfile::tempdir().unwrap();
        let mut rules = rules(dir.path());
        let ls = json!({ "CommandLine": "ls" });
        let out = json!({ "CommandLine": "docker ps", "BypassSandbox": true });
        assert_eq!(of("run_command", &ls, &rules), Verdict::Runs);
        assert_eq!(of("run_command", &out, &rules), Verdict::Beyond);
        let capi = json!({ "CommandLine": "capi whoami", "BypassSandbox": true });
        assert_eq!(of("run_command", &capi, &rules), Verdict::Runs);
        assert_eq!(of("jira_create_issue", &json!({}), &rules), Verdict::Beyond);
        for tool in ["run_workflow", "ask_question"] {
            let no = of(tool, &json!({}), &rules);
            assert!(matches!(no, Verdict::Refused(_)), "{tool}");
        }
        let force = json!({ "CommandLine": "cd a && git push --force", "BypassSandbox": true });
        let no = of("run_command", &force, &rules);
        assert!(matches!(no, Verdict::Refused(_)));

        rules.asks = false;
        let no = of("run_command", &out, &rules);
        assert!(matches!(no, Verdict::Refused(_)));
    }

    #[test]
    fn files_are_written_in_the_runs_own_folders_only() {
        let dir = tempfile::tempdir().unwrap();
        let rules = rules(dir.path());
        std::fs::create_dir_all(dir.path().join(".git/hooks")).unwrap();
        std::os::unix::fs::symlink("/etc", dir.path().join("link")).unwrap();
        for (file, want) in [
            ("a/new/file.rs", Verdict::Runs),
            (".git/hooks/pre-push", Verdict::Beyond),
            ("link/hosts", Verdict::Beyond),
            ("a/../../b", Verdict::Beyond),
        ] {
            let path = dir.path().join(file);
            let args = json!({ "Path": path, "Content": "x" });
            assert_eq!(of("write_file", &args, &rules), want, "{file}");
        }
        let c = call(&json!({ "name": "read_file", "args": {} })).unwrap();
        assert!(matches!(verdict(&c, None, None), Verdict::Refused(_)));
    }

    #[test]
    fn a_command_passed_only_when_it_says_so() {
        let ended = |result: &str| {
            let raw = json!({
                "conversationId": "s", "rootConversationId": "s", "cwd": "/w", "error": "",
                "result": result,
                "toolCall": { "id": "c", "name": "run_command", "args": { "CommandLine": "make" } },
            });
            let (event, p) = told("PostToolUse", &raw);
            (event, p["is_interrupt"].as_bool())
        };
        let failed = |stopped| ("PostToolUseFailure".to_owned(), Some(stopped));
        let ok = ended("Duration: 6s\nCommand exited with code 0.\n\nCommand output:\n");
        assert_eq!(ok, ("PostToolUse".to_owned(), None));
        assert_eq!(ended("Command exited with code 2.\n"), failed(false));
        assert_eq!(ended("Step was canceled"), failed(true));
    }

    #[test]
    fn a_hook_carries_the_messages_and_the_tokens_but_not_every_word() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("t.jsonl");
        let lines = [
            r#"{"step_index":0,"type":"USER_INPUT","content":"go"}"#,
            r#"{"step_index":1,"type":"GENERIC","content":"output"}"#,
            r#"{"step_index":2,"type":"PLANNER_RESPONSE","input_tokens":5,"content":"Done."}"#,
        ];
        std::fs::write(&log, lines.join("\n")).unwrap();
        let raw = json!({
            "conversationId": "b", "rootConversationId": "a", "transcriptPath": log,
            "terminationReason": "NO_TOOL_CALL", "fullyIdle": true, "error": "",
        });
        let (event, p) = told("Stop", &raw);
        assert_eq!((event.as_str(), &p["agent_id"]), ("Stop", &json!("b")));
        assert_eq!(p["last_assistant_message"], "Done.");
        assert_eq!(p["log"].as_array().unwrap().len(), 2);
        assert_eq!(
            p["log"][1],
            json!({"step_index":2,"type":"PLANNER_RESPONSE","input_tokens":5})
        );
    }
}
