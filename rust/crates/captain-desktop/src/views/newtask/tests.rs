use captain_protocol::{Api, CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::form::{REPOS_SHOWN, shown_repos};
use super::*;
use crate::views::Call;

const ID: &str = "t_0123456789abcdef0123456789abcdef";

fn repos(is_repo: bool, names: &[&str]) -> Repos {
    Repos::from_result(&json!({
        "workspace": "/w", "workspaceIsRepo": is_repo, "repos": names,
    }))
}

fn form(title: &str) -> Form {
    Form {
        title: title.into(),
        ..Form::default()
    }
}

/// Every call the flow makes must be one the daemon accepts.
fn call(step: Step) -> Call {
    let Step::Call(c) = step else {
        panic!("expected a call, got {step:?}");
    };
    Api::get()
        .and_then(|a| a.check_params(c.method, &c.params))
        .unwrap_or_else(|e| panic!("{} params {}: {e}", c.method, c.params));
    c
}

fn task(version: u64) -> Value {
    json!({"task": {"id": ID, "version": version}})
}

#[test]
fn plan_mode_makes_a_draft_and_stops() {
    let t = form("  记账脚本 ")
        .check(&repos(true, &[]))
        .unwrap_or_else(|e| panic!("{e:?}"));
    let (mut flow, first) = Flow::start(t);
    let c = call(first);
    assert_eq!(c.method, "task.create");
    assert_eq!(c.params, json!({"title": "记账脚本", "phase": "draft"}));
    assert_eq!(flow.answer(Ok(task(1))), Step::Done { id: ID.into() });
}

#[test]
fn run_mode_needs_brief_and_acceptance_then_approves() {
    let mut f = Form {
        mode: Mode::Run,
        ..form("改 README")
    };
    let errs = f.check(&repos(true, &[])).err().unwrap_or_default();
    let fields: Vec<_> = errs.iter().map(|(f, _)| *f).collect();
    assert_eq!(fields, [Field::Brief, Field::Acceptance]);
    assert!(errs[0].1.contains("直接跑"));
    f.brief = "加一段".into();
    f.acceptance = "README 有新段落".into();
    f.model = Some("sonnet".into());
    f.effort = Some("high".into());
    let (mut flow, first) = Flow::start(
        f.check(&repos(true, &[]))
            .unwrap_or_else(|e| panic!("{e:?}")),
    );
    let c = call(first);
    assert_eq!(c.params["model"], "sonnet");
    assert_eq!(c.params["effort"], "high");
    assert_eq!(c.params["brief"], "加一段");
    assert_eq!(call(flow.answer(Ok(task(1)))).method, "task.get");
    let approve = call(flow.answer(Ok(task(3))));
    assert_eq!(approve.method, "plan.approve");
    assert_eq!(approve.params, json!({"id": ID, "expectVersion": 3}));
    assert_eq!(flow.answer(Ok(json!({}))), Step::Done { id: ID.into() });
}

#[test]
fn a_failed_approval_still_opens_the_draft() {
    let f = Form {
        mode: Mode::Run,
        brief: "b".into(),
        acceptance: "a".into(),
        ..form("x")
    };
    let (mut flow, _) = Flow::start(
        f.check(&repos(true, &[]))
            .unwrap_or_else(|e| panic!("{e:?}")),
    );
    flow.answer(Ok(task(1)));
    flow.answer(Ok(task(1)));
    let e = CaptainError::new(ErrorCode::Validation, "plan check failed").with_hint("fix it");
    let Step::Failed { task, message, .. } = flow.answer(Err(e)) else {
        panic!("expected failure");
    };
    assert_eq!(task.as_deref(), Some(ID));
    assert!(
        message.contains("草稿已建好") && message.contains("fix it"),
        "{message}"
    );
}

#[test]
fn a_workspace_of_repositories_asks_which() {
    let r = repos(false, &["api", "web"]);
    let errs = form("x").check(&r).err().unwrap_or_default();
    assert_eq!(errs.first().map(|e| e.0), Some(Field::Repo));
    let f = Form {
        repo: RepoChoice::Existing("web".into()),
        ..form("x")
    };
    let (_, first) = Flow::start(f.check(&r).unwrap_or_else(|e| panic!("{e:?}")));
    assert_eq!(call(first).params["repo"], "web");
    let f = Form {
        repo: RepoChoice::None,
        ..form("x")
    };
    let (_, first) = Flow::start(f.check(&r).unwrap_or_else(|e| panic!("{e:?}")));
    assert_eq!(call(first).params["noRepo"], true);
}

#[test]
fn plus_name_makes_the_repository_first() {
    let r = repos(false, &["api"]);
    let f = Form {
        repo: RepoChoice::New {
            name: " budget ".into(),
            github: true,
        },
        ..form("记账")
    };
    let (mut flow, first) = Flow::start(f.check(&r).unwrap_or_else(|e| panic!("{e:?}")));
    let c = call(first);
    assert_eq!(c.method, "repo.create");
    assert_eq!(c.params, json!({"name": "budget", "github": true}));
    let made = json!({"repo": "budget", "path": "/w/budget",
        "remote": {"state": "asked", "url": null, "askId": null, "error": null}});
    let c = call(flow.answer(Ok(made)));
    assert_eq!(
        (c.method, &c.params["repo"]),
        ("task.create", &json!("budget"))
    );
    assert_eq!(flow.repo_made.as_deref(), Some("budget"));
    assert!(
        flow.notes.iter().any(|n| n.contains("等你处理")),
        "{:?}",
        flow.notes
    );
}

#[test]
fn bad_or_taken_repository_names_are_caught() {
    let r = repos(false, &["api"]);
    for (name, says) in [
        ("", "名字"),
        (".x", "不能以 ."),
        ("中文", "英文"),
        ("api", "直接在列表里选"),
    ] {
        let f = Form {
            repo: RepoChoice::New {
                name: name.into(),
                github: false,
            },
            ..form("x")
        };
        let errs = f.check(&r).err().unwrap_or_default();
        assert!(
            errs.iter()
                .any(|(f, m)| *f == Field::Repo && m.contains(says)),
            "{name}: {errs:?}"
        );
    }
    let f = Form {
        repo: RepoChoice::New {
            name: "budget".into(),
            github: false,
        },
        ..form("x")
    };
    let (mut flow, _) = Flow::start(f.check(&r).unwrap_or_else(|e| panic!("{e:?}")));
    let Step::Failed {
        field,
        message,
        task,
    } = flow.answer(Err(CaptainError::new(ErrorCode::Conflict, "exists")))
    else {
        panic!("expected failure");
    };
    assert_eq!((field, task), (Some(Field::Repo), None));
    assert!(message.contains("已经有 budget"));
}

#[test]
fn title_rules() {
    assert!(form("   ").check(&repos(true, &[])).is_err());
    assert!(form(&"字".repeat(201)).check(&repos(true, &[])).is_err());
    assert!(form(&"字".repeat(200)).check(&repos(true, &[])).is_ok());
    // An odd system.repos answer must not block the form.
    assert!(Repos::from_result(&json!({})).workspace_is_repo);
}

#[test]
fn form_errors_speak_english_when_asked() {
    crate::ui::language::set_for_this_thread(Some(true));
    let errs = form(" ").check(&repos(true, &[])).err().unwrap_or_default();
    assert_eq!(errs[0], (Field::Title, "Write a title".to_owned()));
    crate::ui::language::set_for_this_thread(None);
}

#[test]
fn a_long_repository_list_is_cut_and_searched() {
    let names: Vec<String> = (0..20)
        .map(|n| format!("acme/api-{n:02}"))
        .chain(["Tools/cli".to_owned()])
        .collect();
    let (shown, more) = shown_repos(&names, "", &RepoChoice::Unset);
    assert_eq!((shown.len(), more), (REPOS_SHOWN, 9));
    let (shown, more) = shown_repos(&names, " tools ", &RepoChoice::Unset);
    assert_eq!((shown, more), (vec!["Tools/cli".to_owned()], 0));
    // The picked one stays in view and is not counted as hidden.
    let picked = RepoChoice::Existing("acme/api-19".to_owned());
    let (shown, more) = shown_repos(&names, "", &picked);
    assert_eq!((shown.len(), more), (REPOS_SHOWN + 1, 8));
    let (shown, _) = shown_repos(&names, "cli", &picked);
    assert_eq!(shown, ["acme/api-19", "Tools/cli"]);
}
