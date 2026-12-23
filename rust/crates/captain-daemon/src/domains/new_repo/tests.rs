use std::process::Command;

use captain_core::{AskListParams, AskState, RunRole};
use captain_protocol::ErrorCode;
use serde_json::json;

use super::remote;
use crate::domain::CallOptions;
use crate::testkit::{Harness, RunCall, settle};

fn git_out(dir: &std::path::Path, args: &[&str]) -> String {
    let mut c = Command::new("git");
    c.current_dir(dir).args(args);
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("GIT_") {
            c.env_remove(k);
        }
    }
    String::from_utf8_lossy(&c.output().unwrap().stdout)
        .trim()
        .to_owned()
}

#[tokio::test]
async fn the_person_makes_a_repo_a_task_can_run_in() {
    // Luke 12/20: a workspace of repositories, and the work needs a new one.
    let h = Harness::new(false).await;
    let r = h
        .ok(
            "repo.create",
            json!({"name": "budget", "description": "Monthly budget"}),
        )
        .await;
    assert_eq!(r["repo"], "budget");
    assert_eq!(r["remote"]["state"], "none");
    let path = h.ws.join("budget");
    assert_eq!(git_out(&path, &["branch", "--show-current"]), "main");
    assert_eq!(git_out(&path, &["log", "--format=%s"]), "Initial commit");
    assert_eq!(
        std::fs::read_to_string(path.join("README.md")).unwrap(),
        "# budget\n\nMonthly budget\n"
    );
    let repos = h.ok("system.repos", json!({})).await;
    assert_eq!(repos["repos"], json!(["budget"]));
    let t = h
        .ok(
            "task.create",
            json!({"title": "x", "repo": "budget", "brief": "b", "acceptance": "a"}),
        )
        .await;
    assert_eq!(t["task"]["repo"], "budget");
}

#[tokio::test]
async fn an_existing_directory_or_bad_name_is_refused() {
    let h = Harness::new(false).await;
    h.ok("repo.create", json!({"name": "a"})).await;
    let e = h
        .user("repo.create", json!({"name": "a"}))
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Conflict);
    assert!(e.hint.unwrap().contains("--repo a"));
    // #416: made locally first, then "put it on GitHub": the same call asks for the copy.
    let captain = h.agent(RunRole::Captain, None);
    let r = h
        .call_as(
            &captain,
            "repo.create",
            json!({"name": "a", "github": true}),
            CallOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(r["remote"]["state"], "asked");
    std::fs::create_dir_all(h.ws.join("notes")).unwrap();
    let e = h
        .user("repo.create", json!({"name": "notes"}))
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Conflict);
    for bad in ["..", ".hidden", "a/b", ""] {
        let e = h
            .user("repo.create", json!({"name": bad}))
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Validation, "{bad}");
    }
}

#[tokio::test]
async fn only_the_person_and_captain_make_repos() {
    let h = Harness::new(true).await;
    let t = h.ok("task.create", json!({"title": "w"})).await;
    let id = t["task"]["id"].as_str().unwrap();
    let worker = h.agent(RunRole::Worker, Some(id));
    let e = h
        .call_as(
            &worker,
            "repo.create",
            json!({"name": "w"}),
            CallOptions::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Forbidden);
    assert!(!h.ws.join("w").exists());
}

#[tokio::test]
async fn captain_asks_before_a_github_copy() {
    let h = Harness::new(false).await;
    let captain = h.agent(RunRole::Captain, None);
    let r = h
        .call_as(
            &captain,
            "repo.create",
            json!({"name": "site", "github": true}),
            CallOptions::default(),
        )
        .await
        .unwrap();
    // The local repository is there at once; GitHub waits for the person.
    assert!(h.ws.join("site/.git").exists());
    assert_eq!(r["remote"]["state"], "asked");
    let ask_id = r["remote"]["askId"].as_str().unwrap().to_owned();
    let open = h
        .store
        .query(|c| {
            c.ask_list(&AskListParams {
                state: Some(AskState::Open),
                ..AskListParams::default()
            })
        })
        .unwrap();
    let ask = open.items.iter().find(|a| a.id == ask_id).unwrap();
    assert_eq!(ask.route_to, "user");
    let parsed = remote::parse(ask).unwrap();
    assert_eq!(parsed.name, "site");
    assert!(!parsed.public);
    assert_eq!(parsed.by, "captain");
    // Words are refused, not read as a deny (#413).
    let e = h
        .user("ask.answer", json!({"id": ask_id, "text": "允许"}))
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Validation);
    assert!(e.hint.unwrap().contains("ask decide"));
    h.ok("ask.decide", json!({"id": ask_id, "decision": "deny"}))
        .await;
    settle().await;
    let told = h.runs.calls().into_iter().any(
        |c| matches!(c, RunCall::Notify(t) if t.contains("did not allow") && t.contains("site")),
    );
    assert!(told, "Captain hears the answer");
    assert_eq!(git_out(&h.ws.join("site"), &["remote"]), "");
}

#[tokio::test]
async fn nothing_is_made_where_no_task_could_work() {
    // Desktop line N 12/20: a workspace inside Captain's home got the repo, then task.create
    // refused it and left it behind.
    let h = Harness::workspace_in_home().await;
    let e = h
        .user("repo.create", json!({"name": "x"}))
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Validation);
    assert!(e.message.contains("Captain's home"), "{}", e.message);
    assert!(!h.ws.join("x").exists());
}

#[tokio::test]
async fn the_same_name_twice_at_once_makes_one_whole_repo() {
    let h = Harness::new(false).await;
    for i in 0..5 {
        let name = format!("r{i}");
        let make = || h.user("repo.create", json!({"name": name}));
        let (a, b, c) = tokio::join!(make(), make(), make());
        let all = [a, b, c];
        assert_eq!(all.iter().filter(|r| r.is_ok()).count(), 1, "{all:?}");
        for e in all.into_iter().filter_map(Result::err) {
            assert_eq!(e.code, ErrorCode::Conflict, "{e:?}");
        }
        let log = git_out(&h.ws.join(&name), &["log", "--format=%s"]);
        assert_eq!(log, "Initial commit");
    }
}
