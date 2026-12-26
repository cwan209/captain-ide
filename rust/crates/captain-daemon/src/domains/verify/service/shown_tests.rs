use captain_adapters::{Adapter as _, ClaudeCode};
use captain_core::BrowserRecordParams;
use serde_json::json;

use super::*;
use crate::testkit::Harness;

fn verdict(result: &str, summary: &str) -> RecordParams {
    serde_json::from_value(json!({ "result": result, "summary": summary })).unwrap()
}

#[test]
fn only_what_passes_has_to_be_shown() {
    let shop = "1. the shop works in a browser\n2. tests pass";
    let page = |p: &RecordParams| passed(shop, p).any(about_a_page);
    assert!(page(&verdict("pass", "all 2 criteria hold")));
    assert!(!about_a_page("the man page names --json"));
    assert!(about_using_it("在浏览器里从报名到登录走一遍"));
    assert!(!about_using_it("the sign-in page is as in the mockup"));
    let no = "- [unchecked] 在浏览器里走一遍: 没有 Chrome\n- [pass] 测试通过";
    assert!(!page(&verdict("partial", no)));
    // A check that says it saw no page may name the page in what it read.
    let read = "- [pass] 原首页的新闻都仍在网站上\n- [unchecked] 手机宽度下的网页: 浏览器打不开";
    assert!(admits_no_page(&verdict("partial", read)));
    assert!(!admits_no_page(&verdict("pass", read)));
    assert!(!admits_no_page(&verdict(
        "partial",
        "- [pass] 网站能打开\n- [unchecked] 部署: 没有网络"
    )));
    let yes = "- [pass] 在浏览器里走一遍\n- [fail] 测试通过: 2 个失败";
    assert!(page(&verdict("partial", yes)));
}

#[test]
fn the_person_may_go_without_a_look_at_the_page() {
    let told = [
        "an agent asked: Quoll 的浏览器反复崩溃，怎么办？ The person answered: 我看过了或不用看，按现状交付"
            .to_owned(),
        "an agent asked: which port? The person answered: 随便哪个都可以".to_owned(),
    ];
    let goes = |line: &str| person_goes_without(&verdict("pass", line), &told);
    let says = |quote: &str| {
        goes(&format!(
            "- [pass] 在浏览器打开显示正常：没有看，用户说{quote}"
        ))
    };
    assert!(says("\"不用看，按现状交付\""));
    assert!(says("“我看过了或不用看，按现状交付”"));
    assert!(!says("\"看过了，很好\""), "made up");
    assert!(!says("\"浏览器反复崩溃\""), "the agent's words");
    assert!(!says("\"随便哪个都可以\""), "about something else");
    assert!(!says("按现状交付"), "no quote");
    assert!(!goes("- [unchecked] 显示正常：用户说\"按现状交付\""));
    // What they asked for, quoted from the page, says nothing of a look.
    let wish = ["网站首页加上\"开放时间\"一栏".to_owned()];
    let on_it = verdict("pass", "- [pass] 首页有\"开放时间\"一栏，和网页设计一致");
    assert!(!person_goes_without(&on_it, &wish));
    let english = ["Leave the website as it is, no need to look".to_owned()];
    let line = "- [pass] home page: not looked at, the person said \"as it is, no need to look\"";
    assert!(person_goes_without(&verdict("pass", line), &english));
}

#[test]
fn a_criterion_names_what_has_to_run() {
    for (line, want) in [
        ("`npm run acceptance` ends with 0", Some("acceptance")),
        ("`npm test` passes", Some("npm test")),
        (
            "`python3 tools/seed.py --all` fills the shop",
            Some("seed.py"),
        ),
        ("`./scripts/start.sh` starts it", Some("start.sh")),
        ("脚本能启动网站并登录", Some("")),
        ("the prices in `src/app.ts` are in `A$`", None),
        ("a TypeScript build", None),
    ] {
        let got = wanted(line);
        assert_eq!(got.first().map(|w| w.join(" ")).as_deref(), want, "{line}");
    }
}

#[test]
fn reading_a_script_is_not_running_it() {
    let wants = |w: &str| wanted(w).remove(0);
    let start = wants("`./scripts/start.sh`");
    assert!(!runs(
        "cat scripts/start.sh; git diff -- scripts/start.sh | head",
        &start
    ));
    assert!(runs(
        "cd app && PORT=3 bash scripts/start.sh 2>&1 | tail",
        &start
    ));
    assert!(runs("npm run test -- a", &wants("`npm test`")));
    let any = wants("the script signs in");
    assert!(!runs(
        "cat run.mjs && capi verdict record --result pass",
        &any
    ));
    assert!(runs("node run.mjs", &any));
}

#[test]
fn what_quoll_saw_run_needs_no_second_run() {
    let brief = "## Checks already run on these files\n\nQuoll saw.\n\n- `npm test`: passed (exit code 0), 3 s. The end:\n  ```\n  - `x`: y\n  ```\n\n## Lessons\n- `make z`: no";
    assert_eq!(proven::told_in(brief), ["npm test"]);
    assert!(proven::told_in("- `npm test`: passed").is_empty());
}

#[tokio::test]
async fn a_page_passes_once_the_check_used_it() {
    let h = Harness::new(true).await;
    let new = json!({"title": "Shop", "brief": "b", "phase": "approved",
        "acceptance": "1. a walk through the shop in a browser"});
    let id = h.ok("task.create", new).await["task"]["id"].clone();
    let id = id.as_str().unwrap().to_owned();
    h.domains.worktrees.ensure(&id).await.unwrap();
    let out = h.ok("task.verify", json!({"id": id})).await;
    let run = out["verifierRunId"].as_str().unwrap().to_owned();
    let all = json!({"result": "pass", "passed": 1, "total": 1, "summary": "all 1 criteria hold"});
    let p: RecordParams = serde_json::from_value(all).unwrap();
    let does = |kind: &str, action: &str, url: &str| {
        let payload = json!({"tabId": "b_1", "url": url, "action": action});
        let p = BrowserRecordParams {
            kind: format!("browser.{kind}"),
            root_task_id: id.clone(),
            payload: serde_json::from_value(payload).unwrap(),
        };
        h.store
            .command_as(&format!("run:{run}"), |c, ctx| c.browser_record(ctx, &p))
            .unwrap();
    };
    does("opened", "", "about:blank");
    let e = h.domains.verify.record_from_verifier(&run, &p).unwrap_err();
    assert!(e.body.message.contains("opened none"), "{e}");
    assert!(e.body.message.contains("a walk through the shop"), "{e}");
    does("opened", "", "http://localhost:3000/");
    does("acted", "goto", "http://localhost:3000/list");
    let e = h.domains.verify.record_from_verifier(&run, &p).unwrap_err();
    assert!(e.body.message.contains("only looked"), "{e}");
    does("acted", "click", "http://localhost:3000/list");
    // What `capi browser check` leaves when a table is wider than its box.
    let cut = json!({"tabId": "b_1", "url": "http://localhost:3000/list", "action": "check",
        "widths": [1280], "cutOff": [{"element": "table", "px": 491, "width": 1280}]});
    let look = BrowserRecordParams {
        kind: "browser.acted".into(),
        root_task_id: id.clone(),
        payload: serde_json::from_value(cut).unwrap(),
    };
    h.store
        .command_as(&format!("run:{run}"), |c, ctx| c.browser_record(ctx, &look))
        .unwrap();
    let e = h.domains.verify.record_from_verifier(&run, &p).unwrap_err();
    assert!(e.body.message.contains("Cut off 1: `table`"), "{e}");
    let p = RecordParams {
        summary: "all 1 criteria hold\nCut off 1: meant so, it scrolls".into(),
        ..p
    };
    h.domains.verify.record_from_verifier(&run, &p).unwrap();
}

#[tokio::test]
async fn a_script_passes_once_somebody_ran_it() {
    let logs = tempfile::tempdir().unwrap();
    let h = Harness::with_vars(&[("CLAUDE_CONFIG_DIR", logs.path().to_str().unwrap())]).await;
    let new = json!({"title": "Kit", "brief": "b", "phase": "approved",
        "acceptance": "1. `npm run acceptance` signs in and opens the page"});
    let id = h.ok("task.create", new).await["task"]["id"].clone();
    let id = id.as_str().unwrap().to_owned();
    h.domains.worktrees.ensure(&id).await.unwrap();
    let out = h.ok("task.verify", json!({"id": id})).await;
    let run = out["verifierRunId"].as_str().unwrap().to_owned();
    let mut run = h.store.query(|c| c.run_get(&run)).unwrap().run;
    run.adapter = ClaudeCode::new().id().to_owned();
    let task = h.store.query(|c| c.task_get(&id)).unwrap().task.task;
    let p = verdict("pass", "all 1 criteria hold");
    let verify = &h.domains.verify;
    // Without a log nobody can tell, and the verdict stands.
    verify.accounts_for_what_runs(&task, &run, &p, &[]).unwrap();
    let paths = ClaudeCode::new().session_log_paths(
        h.rt.config.vars(),
        &run.cwd,
        run.session_ref.as_deref().unwrap(),
    );
    std::fs::create_dir_all(paths[0].parent().unwrap()).unwrap();
    let says = |command: &str| {
        let line = json!({"type": "assistant", "timestamp": "2026-12-25T12:00:00.000Z",
            "message": {"content": [{"type": "tool_use", "id": "u1", "name": "Bash",
                "input": {"command": command}}]}});
        std::fs::write(&paths[0], format!("{line}\n")).unwrap();
    };
    says("cat package.json scripts/acceptance.mjs");
    let e = verify
        .accounts_for_what_runs(&task, &run, &p, &[])
        .unwrap_err();
    assert!(e.body.message.contains("`acceptance`"), "{e}");
    says("npm run acceptance && capi verdict record --result pass");
    verify.accounts_for_what_runs(&task, &run, &p, &[]).unwrap();
}

/// The leader may put what the pages look like into the subtask that builds them.
#[tokio::test]
async fn a_page_of_a_subtask_nobody_looked_at_counts_too() {
    let h = Harness::new(true).await;
    let new = async |p: serde_json::Value| {
        let id = h.ok("task.create", p).await["task"]["id"].clone();
        id.as_str().unwrap().to_owned()
    };
    let root = new(json!({"title": "Shop", "brief": "b", "acceptance": "1. it sells"})).await;
    let home = new(json!({"title": "Home", "brief": "b", "parentId": root,
        "acceptance": "1. the first screen is as in mockup page `#home`"}))
    .await;
    let p = json!({"id": home, "expectVersion": 0, "patch": {"intent": "done"}});
    h.ok("task.update", p).await;
    let out = h.ok("task.verify", json!({"id": root})).await;
    let run = out["verifierRunId"].as_str().unwrap().to_owned();
    let p = verdict("pass", "all 1 criteria hold");
    let e = h.domains.verify.record_from_verifier(&run, &p).unwrap_err();
    assert!(e.body.message.contains("opened none"), "{e}");
}
