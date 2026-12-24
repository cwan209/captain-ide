//! `agents.workerLimits: auto` (Rust only, so no golden covers it): a worker runs without a sandbox
//! and Captain's own secrets still stay closed to its file tools.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use captain_adapters::{Adapter, ClaudeCode, Confine, LaunchPlan, SpawnSpec};
use serde_json::{Value, json};

fn worker_spec() -> SpawnSpec {
    let g: Value = serde_json::from_str(include_str!("golden/claude-code.json")).unwrap();
    let all = g["specs"].as_object().unwrap();
    let sandboxed = all
        .values()
        .find(|s| s["role"] == "worker" && s["sandbox"].is_object())
        .expect("a sandboxed worker");
    serde_json::from_value(sandboxed.clone()).unwrap()
}

fn settings(plan: &LaunchPlan) -> Value {
    let file = plan
        .setup_files
        .iter()
        .find(|f| f.path.ends_with("claude-settings.json"))
        .unwrap();
    serde_json::from_str(&file.content).unwrap()
}

/// Those that decide about a command; the one that only says it starts is always there.
fn bash_hooks(settings: &Value) -> usize {
    settings["hooks"]["PreToolUse"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|h| h["matcher"] == "Bash")
        .filter(|h| {
            let command = h["hooks"][0]["command"].as_str().unwrap();
            !command.ends_with(" --starts")
        })
        .count()
}

#[test]
fn a_free_worker_has_no_sandbox_and_no_way_to_captains_secrets() {
    let mut spec = worker_spec();
    if let Some(s) = spec.sandbox.as_mut() {
        s.ssh_agent_socket = Some("/tmp/agent.sock".into());
    }
    let limited = settings(&ClaudeCode::new().plan(&spec).unwrap());
    assert_eq!(limited["sandbox"]["enabled"], true);
    assert_eq!(bash_hooks(&limited), 1);

    spec.policy.confine = Some(Confine::Nothing);
    let plan = ClaudeCode::new().plan(&spec).unwrap();
    let free = settings(&plan);
    assert_eq!(free["sandbox"], json!({ "enabled": false }));
    // The hook that turns a request to leave the sandbox into a card has nothing left to do.
    assert_eq!(bash_hooks(&free), 0);
    assert_eq!(free["permissions"]["deny"], limited["permissions"]["deny"]);
    // The person may take longer than the two minutes Claude's own dialog waits.
    assert_eq!(free["permissions"]["denyInsteadOfPrompting"], true);
    assert!(
        limited["permissions"]
            .get("denyInsteadOfPrompting")
            .is_none()
    );
    let home = &spec.sandbox.as_ref().unwrap().captain_home;
    let home = home.trim_end_matches('/');
    let deny = free["permissions"]["deny"].as_array().unwrap();
    assert!(deny.contains(&json!(format!("Read(/{home}/user.key)"))));
    let keep_out = free["hooks"]["PreToolUse"]
        .as_array()
        .unwrap()
        .iter()
        .any(|h| {
            h["hooks"][0]["command"]
                .as_str()
                .unwrap()
                .contains("--keep-out")
        });
    assert!(keep_out);
    // A question Claude asks itself still reaches the person.
    assert!(free["hooks"]["PermissionRequest"].is_array());
    assert_eq!(
        plan.env.get("SSH_AUTH_SOCK").map(String::as_str),
        Some("/tmp/agent.sock")
    );
}

#[test]
fn a_role_that_hands_work_out_reaches_everything_but_writes_nothing_of_the_repository() {
    let mut spec = worker_spec();
    spec.policy.confine = Some(Confine::ReadOnly);
    spec.policy.sandbox_escape = Some(false);
    spec.policy.read_only_cwd = Some(true);
    let cwd = spec.cwd.clone();
    let sandbox = spec.sandbox.as_mut().unwrap();
    sandbox.git_common_dir = Some("/Users/l/repos/app/.git".into());
    let user = sandbox.user_home.clone();
    let s = settings(&ClaudeCode::new().plan(&spec).unwrap());
    let sb = &s["sandbox"];
    assert_eq!(sb["enabled"], true);
    assert_eq!(sb["allowUnsandboxedCommands"], false);
    assert_eq!(sb["network"]["allowedDomains"], json!(["*"]));
    assert_eq!(sb["network"]["allowAllUnixSockets"], true);
    assert_eq!(sb["credentials"]["preset"], "none");
    let closed = sb["filesystem"]["denyWrite"].as_array().unwrap();
    for f in [
        cwd.as_str(),
        "/Users/l/repos/app/.git",
        "/Users/l/repos/app",
    ] {
        assert!(closed.contains(&json!(f)), "{f}");
    }
    let unread = sb["filesystem"]["denyRead"].as_array().unwrap();
    assert!(!unread.contains(&json!(format!("{user}/.aws"))));
    assert_eq!(bash_hooks(&s), 0, "nothing of it becomes a card");
}

#[test]
fn only_personal_files_are_closed_to_a_worker_with_a_loose_sandbox() {
    let dir = std::env::temp_dir().join(format!("captain-no-sandbox-{}", std::process::id()));
    std::fs::create_dir_all(dir.join(".docker")).unwrap();
    let user = dir.display().to_string();
    let mut spec = worker_spec();
    spec.policy.confine = Some(Confine::Personal);
    spec.sandbox.as_mut().unwrap().user_home.clone_from(&user);
    let s = settings(&ClaudeCode::new().plan(&spec).unwrap());
    std::fs::remove_dir_all(&dir).unwrap();
    let sb = &s["sandbox"];
    assert_eq!(sb["enabled"], true);
    assert_eq!(sb["enableWeakerNetworkIsolation"], true);
    assert_eq!(sb["filesystem"]["allowWrite"], json!(["/"]));
    assert_eq!(sb["network"]["allowedDomains"], json!(["*"]));
    let has = |list: &Value, f: &str| {
        let path = json!(format!("{user}/{f}"));
        list.as_array().unwrap().contains(&path)
    };
    let closed = &sb["filesystem"]["denyWrite"];
    for f in [".zshrc", ".ssh", ".claude", ".npmrc", ".docker/config.json"] {
        assert!(has(closed, f), "{f}");
    }
    // Its folder does not exist, and would be closed whole.
    assert!(!has(closed, ".cargo/credentials.toml"));
    for f in [".ssh", ".aws"] {
        assert!(has(&sb["filesystem"]["denyRead"], f), "{f}");
    }
    let deny = s["permissions"]["deny"].as_array().unwrap();
    assert!(deny.contains(&json!(format!("Read(/{user}/.ssh/id_ed25519)"))));
    // The sandbox does not hold the file tools. Not a rule: no yes could lift it for Bash.
    assert!(!deny.contains(&json!(format!("Edit(/{user}/.zshrc)"))));
    let hooks = s["hooks"]["PreToolUse"].as_array().unwrap();
    assert!(hooks.iter().any(|h| {
        let c = h["hooks"][0]["command"].as_str().unwrap();
        c.contains("--keep-out") && c.contains(&format!("'{user}/.zshrc'"))
    }));
    assert_eq!(s["permissions"]["denyInsteadOfPrompting"], true);
    // A step that must touch them asks the person.
    assert_eq!(bash_hooks(&s), 1);
}

#[test]
fn the_loose_sandbox_closes_other_terminals_and_a_verifier_cannot_leave_it() {
    let mut spec = worker_spec();
    spec.policy.confine = Some(Confine::Personal);
    let worker = settings(&ClaudeCode::new().plan(&spec).unwrap());
    spec.policy.sandbox_escape = Some(false);
    let verifier = settings(&ClaudeCode::new().plan(&spec).unwrap());
    let ttys = json!("/dev/ttys*");
    for s in [&worker, &verifier] {
        for list in ["denyRead", "denyWrite"] {
            let list = s["sandbox"]["filesystem"][list].as_array().unwrap();
            assert!(list.contains(&ttys));
        }
    }
    assert_eq!(verifier["sandbox"]["allowUnsandboxedCommands"], false);
    assert_eq!(worker["sandbox"]["allowUnsandboxedCommands"], true);
    // The hook asks for a worker's way out. A verifier has none, and every host is open to it.
    assert_eq!((bash_hooks(&worker), bash_hooks(&verifier)), (1, 0));
}

/// Bash as well as the file tools, for which the hook decides (12/23).
#[test]
fn captains_files_and_other_tasks_are_closed_to_the_commands_of_a_loose_sandbox() {
    let dir = std::env::temp_dir().join(format!("captain-home-files-{}", std::process::id()));
    let own = dir.join("worktrees/t_own");
    for d in ["worktrees/t_own", "worktrees/t_other", "new-in-later"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    std::fs::write(dir.join("desktop-chat-draft.json"), "{}").unwrap();
    let socket = std::os::unix::net::UnixListener::bind(dir.join("captaind.sock")).unwrap();
    let home = dir.display().to_string();
    let mut spec = worker_spec();
    spec.cwd = own.display().to_string();
    spec.policy.confine = Some(Confine::Personal);
    spec.sandbox
        .as_mut()
        .unwrap()
        .captain_home
        .clone_from(&home);
    let s = settings(&ClaudeCode::new().plan(&spec).unwrap());
    drop(socket);
    std::fs::remove_dir_all(&dir).unwrap();
    let closed = s["sandbox"]["filesystem"]["denyWrite"].as_array().unwrap();
    let has = |f: &str| closed.contains(&json!(format!("{home}/{f}")));
    for f in [
        "user.key",
        // Not there yet: whoever adds a sign-in is the person after the next daemon start.
        "web-sessions.json",
        "desktop-chat-draft.json",
        "new-in-later",
        "worktrees/t_other",
    ] {
        assert!(has(f), "{f}");
    }
    // Its own work, what holds it, and the way to the daemon.
    for f in ["worktrees/t_own", "worktrees", "captaind.sock"] {
        assert!(!has(f), "{f}");
    }
}

#[test]
fn a_run_writes_its_own_temporary_directory_and_no_other_runs() {
    let mut spec = worker_spec();
    spec.policy.confine = Some(Confine::Personal);
    let without = ClaudeCode::new().plan(&spec).unwrap();
    assert!(!without.env.contains_key("CLAUDE_CODE_TMPDIR"));

    let all = std::env::temp_dir().join(format!("captain-own-tmp-{}", std::process::id()));
    // As macOS's `/tmp`: the sandbox knows only the resolved path.
    let link = all.join("link");
    std::fs::create_dir_all(all.join("real/8dd680cf")).unwrap();
    std::os::unix::fs::symlink(all.join("real"), &link).unwrap();
    let mine = link.join("8dd680cf").display().to_string();
    spec.tmp_dir = Some(mine.clone());
    let plan = ClaudeCode::new().plan(&spec).unwrap();
    assert_eq!(plan.env.get("CLAUDE_CODE_TMPDIR"), Some(&mine));
    let real = std::fs::canonicalize(all.join("real")).unwrap();
    let real = format!("{}/", real.display());
    std::fs::remove_dir_all(&all).unwrap();
    let closed = settings(&plan)["sandbox"]["filesystem"]["denyWrite"].clone();
    let patterns: Vec<&str> = closed
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p.as_str()?.strip_prefix(&real))
        .collect();
    // One for each letter of the name and one for what goes on after it.
    assert_eq!(patterns.len(), 9, "{patterns:?}");
    assert!(patterns.contains(&"8dd680cf?*") && patterns.contains(&"[-0-79a-z_]*"));
}
