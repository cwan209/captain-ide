//! How a Gemini worker starts: what it may touch, who decides about the rest, and what it is told.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use captain_adapters::gemini::{hooks::Rules, is_gemini_model, launch::plan};
use captain_adapters::{AgentRole, LaunchPlan, Resume, SpawnSpec};
use serde_json::{Value, json};

fn worker_spec() -> SpawnSpec {
    let g: Value = serde_json::from_str(include_str!("golden/claude-code.json")).unwrap();
    let all = g["specs"].as_object().unwrap();
    let of = all
        .values()
        .find(|s| s["role"] == "worker" && s["sandbox"].is_object())
        .expect("a sandboxed worker");
    let mut spec: SpawnSpec = serde_json::from_value(of.clone()).unwrap();
    spec.model = "gemini-4-neon".into();
    spec.effort = Some("max".into());
    spec
}

fn flag<'a>(plan: &'a LaunchPlan, name: &str) -> Option<&'a str> {
    let at = plan.args.iter().position(|a| a == name)?;
    Some(&plan.args[at + 1])
}

fn settings(plan: &LaunchPlan) -> Value {
    serde_json::from_str(flag(plan, "--settings").unwrap()).unwrap()
}

fn written<'a>(plan: &'a LaunchPlan, end: &str) -> &'a str {
    let file = plan.setup_files.iter().find(|f| f.path.ends_with(end));
    &file.expect(end).content
}

fn rules(plan: &LaunchPlan) -> Rules {
    serde_json::from_str(written(plan, "/gemini-rules.json")).unwrap()
}

#[test]
fn it_starts_with_the_brief_and_goes_on_with_a_note() {
    let mut spec = worker_spec();
    let p = plan(&spec).unwrap();
    assert_eq!(
        (p.file.as_str(), p.args[0].as_str()),
        ("agy", "--no-server")
    );
    assert_eq!(flag(&p, "-i"), Some(spec.brief.as_str()));
    assert_eq!(flag(&p, "--model"), Some("gemini-4-neon"));
    assert_eq!(flag(&p, "--effort"), Some("xhigh"));
    // Its `auto` has a model look again at what the hook has decided.
    assert_eq!(flag(&p, "--mode"), Some("accept-edits"));
    assert_eq!(flag(&p, "--conversation"), None);
    assert!(p.env.keys().all(|k| !k.starts_with("CLAUDE")));

    let note = Some(String::new());
    spec.resume = Some(Resume { note });
    spec.model = "gemini".into();
    let p = plan(&spec).unwrap();
    assert_eq!(flag(&p, "--conversation"), Some(spec.session_ref.as_str()));
    assert!(p.idle_at_start && flag(&p, "-i").is_none() && flag(&p, "--model").is_none());
}

#[test]
fn a_key_of_the_persons_goes_along_and_no_other_variable() {
    let mut spec = worker_spec();
    for key in ["GEMINI_API_KEY", "GOOGLE_API_KEY"] {
        spec.host_env.insert(key.into(), "k".into());
    }
    let env = plan(&spec).unwrap().env;
    assert_eq!(env.get("GEMINI_API_KEY").map(String::as_str), Some("k"));
    assert!(!env.contains_key("GOOGLE_API_KEY"));
}

#[test]
fn it_writes_its_worktree_and_git_data_but_not_its_own_rules() {
    let spec = worker_spec();
    let p = plan(&spec).unwrap();
    let s = settings(&p);
    assert_eq!(s["enableTerminalSandbox"], json!(true));
    let has = |list: &str, rule: String| {
        let list = s["permissions"][list].as_array().unwrap();
        list.contains(&json!(rule))
    };
    let git = "/Users/l/repo/.git";
    assert!(has("allow", format!("write_file({})", spec.cwd)));
    assert!(has("allow", format!("write_file({git})")));
    for closed in [
        format!("{git}/hooks"),
        format!("{}/agy", spec.run_dir),
        format!("{}/.agents/hooks.json", spec.cwd),
        "/Users/l/.ssh".to_owned(),
    ] {
        assert!(has("deny", format!("write_file({closed})")), "{closed}");
    }
    assert!(has("deny", "read_file(/Users/l/.captain/user.key)".into()));
}

#[test]
fn every_call_passes_the_hook_that_knows_the_rules() {
    let mut spec = worker_spec();
    let p = plan(&spec).unwrap();
    let hooks: Value = serde_json::from_str(written(&p, "/agy/.agents/hooks.json")).unwrap();
    let before = &hooks["quoll"]["PreToolUse"][0];
    assert_eq!(before["matcher"], "*");
    let command = before["hooks"][0]["command"].as_str().unwrap();
    assert!(command.contains(" hook --gemini PreToolUse '"), "{command}");
    assert!(command.ends_with("/gemini-rules.json'"), "{command}");
    let r = rules(&p);
    assert!(r.asks && r.deny.contains(&"Bash(git push --force:*)".to_owned()));
    assert!(r.writes.contains(&spec.cwd));

    spec.policy.sandbox_escape = Some(false);
    let p = plan(&spec).unwrap();
    assert!(!rules(&p).asks);
    // Outside it only `capi` runs, which has to reach the daemon on macOS.
    let told = written(&p, "/AGENTS.md");
    assert!(
        !told.contains("shows the person a card") && told.contains("Such a command needs no card")
    );
}

#[test]
fn it_is_told_of_its_own_sandbox_not_of_claudes() {
    let p = plan(&worker_spec()).unwrap();
    let told = written(&p, "/AGENTS.md");
    assert!(told.contains("BypassSandbox") && told.contains("CLAUDE.md"));
    for other in ["dangerouslyDisableSandbox", "session inbox", "auto mode"] {
        assert!(!told.contains(other), "{other}");
    }
}

#[test]
fn it_only_works_on_tasks_and_in_a_terminal_so_far() {
    for role in [AgentRole::Captain, AgentRole::Leader, AgentRole::Verifier] {
        let mut spec = worker_spec();
        spec.role = role;
        assert!(plan(&spec).is_err(), "{role:?}");
    }
    let mut spec = worker_spec();
    spec.interactive = Some(false);
    assert!(plan(&spec).is_err());
}

#[test]
fn the_models_name_says_whose_it_is() {
    for m in ["gemini", "gemini-4-neon", "Gemini-3.8-flash"] {
        assert!(is_gemini_model(m), "{m}");
    }
    for m in ["opus", "gpt-6.2-sol", "my.gateway/gemini-4", ""] {
        assert!(!is_gemini_model(m), "{m}");
    }
}

#[cfg(unix)]
#[test]
fn behind_a_symbolic_link_the_rules_hold_for_the_real_path_too() {
    let base = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("gemini-real");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("real")).unwrap();
    std::os::unix::fs::symlink(base.join("real"), base.join("link")).unwrap();
    let mut spec = worker_spec();
    spec.cwd = base.join("link").display().to_string();
    let real = base.canonicalize().unwrap().join("real");
    let r = rules(&plan(&spec).unwrap());
    assert!(r.writes.contains(&real.display().to_string()));
    // Not there yet, and closed all the same.
    let hooks = real.join(".agents/hooks.json").display().to_string();
    assert!(r.closed.contains(&hooks), "{:?}", r.closed);
}
