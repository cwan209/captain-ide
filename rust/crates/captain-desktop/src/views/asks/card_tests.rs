use serde_json::json;

use super::*;
use crate::store::model::{Run, Verdict};
use crate::store::picks;
use crate::views::status::Status;

fn node(id: &str, parent: Option<&str>, title: &str) -> Node {
    Node {
        id: id.into(),
        title: title.into(),
        parent_id: parent.map(Into::into),
        display_state: "running".into(),
        ..Node::default()
    }
}

fn ask(id: &str, task: Option<&str>, kind: &str, body: &str) -> Ask {
    Ask {
        id: id.into(),
        task_id: task.map(Into::into),
        run_id: Some("r_1".into()),
        kind: kind.into(),
        body: body.into(),
        state: "open".into(),
        ..Ask::default()
    }
}

fn data(asks: Vec<Ask>) -> Data {
    Data {
        nodes: vec![
            node("t_1", None, "主任务"),
            node("t_2", Some("t_1"), "子任务"),
        ],
        loose_asks: asks,
        ..Data::default()
    }
}

fn labels(c: &Card) -> String {
    let labels: Vec<&str> = c.buttons.iter().map(|b| b.label.as_str()).collect();
    labels.join(" · ")
}

#[test]
fn permission_allows_at_once_denies_with_a_reason_and_routes_to_a_live_leader() {
    let mut d = data(vec![ask(
        "a_1",
        Some("t_2"),
        "permission",
        "Bash: rm -rf build",
    )]);
    let c = card(&d, &d.loose_asks[0]);
    assert_eq!((c.kind.label(), c.title.as_str()), ("要你允许", "子任务"));
    assert_eq!(c.path, vec!["主任务".to_owned()]);
    assert_eq!(labels(&c), "允许 · 拒绝…");
    let allow = &c.buttons[0];
    let Act::Call(call) = &allow.act else {
        panic!("{allow:?}")
    };
    assert_eq!(
        (call.call.method, &call.call.params),
        ("ask.decide", &json!({"id": "a_1", "decision": "allow"}))
    );
    assert_eq!(c.buttons[1].act, Act::Text(TextKind::Deny));
    // A reason is optional for a deny, required for an answer.
    assert_eq!(
        submit(&Data::default(), "a_1", TextKind::Deny, "  不许 ").map(|c| c.call.params),
        Some(json!({"id": "a_1", "decision": "deny", "message": "不许"}))
    );
    assert_eq!(
        submit(&Data::default(), "a_1", TextKind::Deny, "").map(|c| c.call.params),
        Some(json!({"id": "a_1", "decision": "deny"}))
    );
    assert_eq!(submit(&Data::default(), "a_1", TextKind::Answer, " "), None);

    d.nodes[0].leader_run_id = Some("r_lead".into());
    d.runs.insert(
        "r_lead".into(),
        Run {
            id: "r_lead".into(),
            ..Run::default()
        },
    );
    let c = card(&d, &d.loose_asks[0]);
    assert_eq!(labels(&c), "允许 · 拒绝… · 转给负责人");
    let Act::Call(route) = &c.buttons[2].act else {
        panic!()
    };
    assert_eq!(route.call.params["routeTo"], json!("leader:r_lead"));
    // An ended leader cannot take it.
    if let Some(r) = d.runs.get_mut("r_lead") {
        r.ended_at = Some("2026-12-20T00:00:00Z".into());
    }
    assert_eq!(labels(&card(&d, &d.loose_asks[0])), "允许 · 拒绝…");
}

#[test]
fn a_terminal_only_permission_takes_the_terminal_over_and_says_why_first() {
    let body = format!("Bash: deploy\n\nClaude Code asks in its own dialog. {ANSWER_IN_TERMINAL}");
    let d = data(vec![ask("a_1", Some("t_2"), "permission", &body)]);
    let c = card(&d, &d.loose_asks[0]);
    assert_eq!(c.kind, Kind::TerminalPermission);
    assert_eq!(
        c.body[0],
        "Claude Code 在它自己的对话框里问。点「去终端回答」到它的终端里答。"
    );
    let late = format!("Bash: ls\n\nQuoll stopped waiting for a decision. {ANSWER_IN_TERMINAL}");
    let d = data(vec![ask("a_2", Some("t_2"), "permission", &late)]);
    assert!(card(&d, &d.loose_asks[0]).body[0].starts_with("等了太久没人处理"));
    assert_eq!(
        c.buttons[0].act,
        Act::TakeOver {
            run: "r_1".into(),
            task: "t_2".into()
        }
    );
}

#[test]
fn each_kind_gets_its_buttons_and_daemon_text_reads_in_chinese() {
    let mut d = data(vec![
        ask(
            "a_1",
            Some("t_1"),
            "plan_review",
            "Plan draft \"写示例\" waits for your review.\nx",
        ),
        ask("a_2", Some("t_2"), "verify_fail", "tests failed"),
        ask(
            "a_3",
            Some("t_2"),
            "interrupted",
            "Run r_1 was working when Quoll stopped; resuming it failed. Start it again.",
        ),
        ask("a_4", None, "question", "用哪个域名？"),
        ask(
            "a_5",
            Some("t_2"),
            "stuck",
            "The worktree of t_2 changed while it was being verified, so the verdict is void.",
        ),
    ]);
    d.nodes[1].verdict = Some(Verdict {
        stage: "commands".into(),
        result: "fail".into(),
        passed: Some(3),
        total: Some(5),
    });
    let cs = cards(&d);
    let summary: Vec<(Kind, String)> = cs.iter().map(|c| (c.kind, labels(c))).collect();
    assert_eq!(
        summary,
        vec![
            (Kind::PlanReview, "去计划页".into()),
            (Kind::VerifyFail, "说要怎么改… · 重新验收 · 不处理".into()),
            (Kind::Interrupted, "打开任务 · 知道了 · 给它留话".into()),
            (Kind::Question, "回答 · 不处理".into()),
            (Kind::Void, "重新验收 · 回答 · 不处理".into()),
        ]
    );
    assert_eq!(cs[0].buttons[0].act, Act::OpenPlan("t_1".into()));
    assert_eq!(cs[0].body, vec!["看过、批准后才开始运行。".to_owned()]);
    assert_eq!(cs[1].body, ["tests failed", "说说要怎么改。"]);
    assert!(!cs[2].body[0].contains("r_1"), "{:?}", cs[2].body);
    assert_eq!((cs[3].title.as_str(), cs[3].path.len()), ("Quoll", 0));
    assert!(cs[4].body[0].starts_with("检查过程中"));
}

#[test]
fn a_failed_check_is_accepted_with_the_daemon_s_words() {
    let mut a = ask(
        "a_2",
        Some("t_2"),
        "verify_fail",
        "Verification of \"子任务\" partial (1/2):\n页面打不开，没法看。\n- [pass] 能编译\n- [unchecked] 页面能打开：没有网络",
    );
    a.options = vec![verdict::ACCEPT.into()];
    let c = &cards(&data(vec![a]))[0];
    assert_eq!(
        (c.label, labels(c).as_str()),
        (
            "没法全部验收",
            "看成果 · 就这样接受 · 说要怎么改… · 重新验收 · 不处理"
        )
    );
    assert!(c.body[1].starts_with("没有哪条没过"), "{:?}", c.body);
    assert_eq!(c.checks.len(), 2);
    assert_eq!(c.buttons[0].act, Act::OpenResult("t_2".into()));
    let Act::Call(s) = &c.buttons[1].act else {
        panic!("{:?}", c.buttons[1]);
    };
    assert_eq!(s.call.method, "ask.answer");
    assert_eq!(s.call.params, json!({"id": "a_2", "text": "Accept as is"}));
}

/// Mac mini 12/22: a failed check and its worker setting the task blocked gave two red cards.
#[test]
fn a_worker_that_stops_after_a_failed_check_shares_its_card() {
    let stuck = ask(
        "a_3",
        Some("t_2"),
        "stuck",
        "Worker r_1 on \"子任务\" (t_2) set the task blocked: it could not finish it. Its last words:\n缺一个密钥。\nDecide: tell the worker how to go on.",
    );
    let d = data(vec![
        ask(
            "a_2",
            Some("t_2"),
            "verify_fail",
            "Verification of \"子任务\" partial (1/2):\n页面打不开。\n- [pass] 能编译\n- [fail] 页面能打开：报错\nDetails: exit 1",
        ),
        stuck.clone(),
    ]);
    let cs = cards(&d);
    assert_eq!((cs.len(), d.asks().count()), (1, 1));
    let c = &cs[0];
    assert_eq!(
        (c.kind, labels(c).as_str()),
        (Kind::VerifyFail, "说要怎么改… · 重新验收 · 不处理")
    );
    assert!(c.body[1].starts_with("worker 也停下来了"), "{:?}", c.body);
    assert_eq!(
        c.details,
        "worker 最后说：\n缺一个密钥。\n\n页面打不开。\n\nexit 1"
    );
    let close = Some(Call::new("ask.dismiss", json!({"id": "a_3"})));
    for b in &c.buttons[1..] {
        assert!(matches!(&b.act, Act::Call(s) if s.after == close), "{b:?}");
    }
    let sent = submit(&d, "a_2", TextKind::Answer, "用测试密钥");
    assert_eq!(sent.and_then(|s| s.after), close);
    // Without a failed check, or on another task, it has its own card.
    assert_eq!(cards(&data(vec![stuck.clone()]))[0].kind, Kind::Blocked);
    let other = ask("a_4", Some("t_1"), "verify_fail", "tests failed");
    assert_eq!(cards(&data(vec![other, stuck])).len(), 2);
}

#[test]
fn next_steps_through_every_ask_and_wraps() {
    let d = data(vec![
        ask("a_1", Some("t_1"), "question", "?"),
        ask("a_2", Some("t_2"), "question", "?"),
    ]);
    assert_eq!(next(&d, None).as_deref(), Some("a_1"));
    assert_eq!(next(&d, Some("a_1")).as_deref(), Some("a_2"));
    assert_eq!(next(&d, Some("a_2")).as_deref(), Some("a_1"));
    assert_eq!(next(&d, Some("gone")).as_deref(), Some("a_1"));
    assert_eq!(next(&data(Vec::new()), None), None);
}

#[test]
fn an_ask_user_question_goes_to_the_terminal_without_its_raw_json() {
    let mut d = data(vec![ask(
        "a_1",
        Some("t_2"),
        "permission",
        r#"AskUserQuestion {"questions":[{"question":"用哪个?"}]}"#,
    )]);
    d.runs.insert(
        "r_1".into(),
        Run {
            id: "r_1".into(),
            agent_status: Some("blocked".into()),
            agent_status_kind: Some("question".into()),
            ..Run::default()
        },
    );
    let c = card(&d, &d.loose_asks[0]);
    assert_eq!(c.kind.label(), "问题，去终端回答");
    assert!(!c.body.concat().contains('{'), "{:?}", c.body);
    assert_eq!(c.body[0], "用哪个?");
    assert_eq!(
        c.buttons[0].act,
        Act::TakeOver {
            run: "r_1".into(),
            task: "t_2".into()
        }
    );
}

#[test]
fn an_ask_user_question_is_known_by_its_tool_and_shows_each_question_even_when_cut() {
    // What the daemon sends: summary, blank line, pretty JSON capped mid-way, with no run
    // status (it lags the ask, or the run is gone).
    let body = "AskUserQuestion\n\n{\n  \"questions\": [\n    {\n      \"question\": \"部署到哪个环境？\",\n      \"header\": \"环境\",\n      \"options\": [{\"label\": \"staging\"}]\n    },\n    {\n      \"question\": \"要不要\\\"先\\\"备份？\",\n      \"opt\n… (120 more characters not shown)";
    let d = data(vec![ask("a_1", Some("t_2"), "permission", body)]);
    let c = card(&d, &d.loose_asks[0]);
    assert_eq!(c.kind, Kind::TerminalQuestion);
    assert_eq!(
        c.body,
        vec![
            "部署到哪个环境？".to_owned(),
            "要不要\"先\"备份？".to_owned(),
            "选项在它的终端里，点「去终端回答」去那里选。".to_owned(),
        ]
    );
    // No question text to read: the card still says where to answer, never the JSON.
    let d = data(vec![ask(
        "a_1",
        Some("t_2"),
        "permission",
        "AskUserQuestion\n\n{\"x\": 1}",
    )]);
    let c = card(&d, &d.loose_asks[0]);
    assert_eq!(
        c.body,
        vec!["选项在它的终端里，点「去终端回答」去那里选。".to_owned()]
    );
}

/// The card said that the agent goes on, while none ran, and left out what helps (LD71, 12/24).
#[test]
fn an_agent_that_did_not_start_after_a_restart_is_not_said_to_go_on() {
    let moved = "Quoll's folder was moved from /a/old to /a/new: this task's work is there, but git knows it at the old place. Nothing is lost. Fix: make a link at the old place, then restart the daemon: ln -s '/a/new' '/a/old'.";
    let d = data(vec![
        ask(
            "a_1",
            Some("t_2"),
            "interrupted",
            &format!(
                "Run r_01a2932009 was idle when the Quoll daemon stopped; starting it failed: {moved} Start it again."
            ),
        ),
        ask(
            "a_2",
            Some("t_2"),
            "interrupted",
            &format!(
                "The Quoll daemon stopped before run r_01a2932009 began, and starting it again failed: {moved} Start it again."
            ),
        ),
    ]);
    let cs = cards(&d);
    assert_eq!(cs.len(), 2);
    for c in &cs {
        let text = c.body.concat();
        assert!(text.contains("没能再启动"), "{text}");
        assert!(text.contains("ln -s '/a/new' '/a/old'"), "{text}");
        assert!(!text.contains("r_01"), "{text}");
    }
}

#[test]
fn a_run_that_carried_on_after_a_restart_is_a_quiet_note_without_ids() {
    let resumed = "Run r_01a2932009 was working when the Quoll daemon stopped. Its session was resumed as r_01a2932081, but the step in progress may not have finished.";
    let failed = "Run r_01a2932009 was working when the Quoll daemon stopped; resuming it failed. Start it again.";
    let d = data(vec![
        ask("a_1", Some("t_2"), "interrupted", resumed),
        ask("a_2", Some("t_2"), "interrupted", failed),
    ]);
    // Only the run that did not come back waits on the person.
    let waiting: Vec<&str> = d.asks().map(|a| a.id.as_str()).collect();
    assert_eq!(waiting, vec!["a_2"]);
    let cs = cards(&d);
    let summary: Vec<(&str, Kind, String)> = cs
        .iter()
        .map(|c| (c.ask_id.as_str(), c.kind, labels(c)))
        .collect();
    assert_eq!(
        summary,
        vec![
            (
                "a_2",
                Kind::Interrupted,
                "打开任务 · 知道了 · 给它留话".into()
            ),
            ("a_1", Kind::Note, "知道了".into()),
        ]
    );
    for c in &cs {
        let text = c.body.concat();
        assert!(!text.contains("r_01"), "{text}");
        assert!(!text.contains("Run "), "{text}");
    }
    assert_eq!(cs[1].kind.label(), "重启后接着跑了");
    assert_eq!(next(&d, Some("a_2")).as_deref(), Some("a_1"));
}

#[test]
fn a_worker_that_did_not_hand_over_reads_in_chinese_with_its_last_words_and_three_ways_out() {
    let body = "Worker r_0c4e22a8 on \"子任务\" (t_d7ff7fe2) ended its turn twice without handing the task over or asking anything. Its last words:\n标题已经抓到了：Example Domain\nDecide: set the task to verify if the work is there (`capi task set t_2 --intent verify`), tell the worker what is missing (`capi run send r_0c4e22a8 --text \"…\"`), or stop it.";
    let d = data(vec![ask("a_1", Some("t_2"), "stuck", body)]);
    let c = card(&d, &d.loose_asks[0]);
    assert_eq!(c.kind, Kind::Handover);
    let text = c.body.concat();
    assert!(text.contains("标题已经抓到了：Example Domain"), "{text}");
    for bad in ["r_0c4e", "t_d7ff", "capi", "Worker", "Decide"] {
        assert!(!text.contains(bad), "{bad} in {text}");
    }
    assert_eq!(labels(&c), "交给验收 · 回复它 · 停止 · 不处理");
    let Act::Call(verify) = &c.buttons[0].act else {
        panic!("{:?}", c.buttons[0].act)
    };
    assert_eq!(verify.call.method, "task.verify");
    assert_eq!(verify.call.params, json!({"id": "t_2"}));
    assert_eq!(verify.after.as_ref().map(|a| a.method), Some("ask.dismiss"));
    let Act::Call(stop) = &c.buttons[2].act else {
        panic!("{:?}", c.buttons[2].act)
    };
    assert_eq!(stop.call.method, "run.stop");
    assert!(
        stop.call.confirmed,
        "the daemon refuses an unconfirmed run.stop"
    );
}

#[test]
fn a_worker_that_set_its_task_blocked_reads_as_not_done_with_its_reason() {
    let body = "Worker r_0c4e22a8 on \"子任务\" (t_d7ff7fe2) set the task blocked: it could not finish it. Its last words:\n你拒绝了 go clean -modcache，缓存还在。\nDecide: tell the worker how to go on (`capi run send r_0c4e22a8 --text \"…\"`), set the task to verify if this is enough (`capi task set t_2 --intent verify`), or stop it.";
    let d = data(vec![ask("a_1", Some("t_2"), "stuck", body)]);
    let c = card(&d, &d.loose_asks[0]);
    assert_eq!((c.kind, c.kind.label()), (Kind::Blocked, "任务没完成"));
    let text = c.body.concat();
    assert!(text.starts_with("agent 卡住了"), "{text}");
    assert!(text.contains("你拒绝了 go clean -modcache"), "{text}");
    for bad in ["r_0c4e", "t_d7ff", "capi", "Decide"] {
        assert!(!text.contains(bad), "{bad} in {text}");
    }
    assert_eq!(labels(&c), "回复它 · 交给验收 · 停止 · 不处理");
    // Right after the person's own "no", it is the outcome of that, not a new problem.
    let body = body.replace(
        "finish it. Its",
        "finish it. The person had denied it a permission. Its",
    );
    let d = data(vec![ask("a_1", Some("t_2"), "stuck", &body)]);
    let c = card(&d, &d.loose_asks[0]);
    assert!(
        c.body.concat().starts_with("你没允许它要的权限"),
        "{:?}",
        c.body
    );
}

#[test]
fn only_a_command_can_be_allowed_for_the_task() {
    let body = "⚠ OUTSIDE SANDBOX · Clear the cache\n\nuv cache clean";
    let d = data(vec![
        ask("a_1", Some("t_2"), "permission", body),
        ask("a_2", Some("t_2"), "permission", "Write: /etc/hosts\n\nx"),
        ask("a_3", None, "permission", body),
        ask(
            "a_4",
            Some("t_2"),
            "permission",
            "⚠ NEEDS YOUR YES · Bash\n\nrm -rf x",
        ),
    ]);
    let of = |id: &str| {
        let a = d.loose_asks.iter().find(|a| a.id == id).unwrap();
        card(&d, a)
    };
    assert_eq!(labels(&of("a_1")), "允许这一次 · 这个任务里都允许 · 拒绝…");
    let c = of("a_1");
    assert_eq!(
        (c.body.concat().as_str(), c.outside),
        ("Clear the cache", true)
    );
    assert_eq!(
        (c.command.as_str(), c.details.as_str()),
        ("uv cache clean", "")
    );
    let Act::Call(send) = &of("a_1").buttons[1].act else {
        panic!("a call")
    };
    assert_eq!(send.call.params["scope"], "task");
    assert_eq!(labels(&of("a_2")), "允许 · 拒绝…");
    assert_eq!(labels(&of("a_3")), "允许 · 拒绝…");
    // Without a sandbox no command leaves one (real Claude, 12/24).
    let c = of("a_4");
    assert_eq!(labels(&c), "允许这一次 · 这个任务里都允许 · 拒绝…");
    assert_eq!((c.command.as_str(), c.outside), ("rm -rf x", false));
}

#[test]
fn a_question_with_options_gets_a_button_for_each_then_answer_and_dismiss() {
    let mut a = ask("a_o", Some("t_2"), "question", "用哪个数据库？");
    a.options = vec!["Postgres".into(), "SQLite".into()];
    let d = data(vec![a]);
    let c = card(&d, &d.loose_asks[0]);
    assert_eq!(labels(&c), "Postgres · SQLite · 自己写… · 不处理");
    assert_eq!(c.buttons[1].label, "SQLite");
    let Act::Call(call) = &c.buttons[1].act else {
        panic!("{:?}", c.buttons[1])
    };
    assert_eq!(
        call.call,
        Call::new("ask.answer", json!({"id": "a_o", "text": "SQLite"}))
    );
}

#[test]
fn a_question_that_holds_nothing_up_says_so_and_what_is_done_meanwhile() {
    let mut a = ask("a_o", Some("t_2"), "question", "一个 PR 还是两个？");
    a.options = vec!["一个".into(), "两个".into()];
    a.goes_on_with = Some("一个".into());
    let d = data(vec![a]);
    let c = card(&d, &d.loose_asks[0]);
    assert_eq!(c.label, "问你，不耽误干活");
    assert_eq!(labels(&c), "一个（先按这个做了） · 两个 · 自己写… · 不处理");
    let Act::Call(call) = &c.buttons[0].act else {
        panic!("{:?}", c.buttons[0])
    };
    assert_eq!(
        call.call,
        Call::new("ask.answer", json!({"id": "a_o", "text": "一个"}))
    );
}

#[test]
fn a_task_that_could_not_start_is_tried_again_or_told_to_captain() {
    let body = "Quoll could not start the leader of \"主任务\": no such model. Fix it and change the task (or start it by hand); Quoll tries again only then, or after a daemon restart.";
    let mut a = ask("a_1", Some("t_1"), "stuck", body);
    a.run_id = None;
    let d = data(vec![a]);
    let c = card(&d, &d.loose_asks[0]);
    assert_eq!(
        (c.label, labels(&c).as_str()),
        ("启动不了", "重试 · 打开任务 · 告诉 Quoll… · 不处理")
    );
    let Act::Call(again) = &c.buttons[0].act else {
        panic!("{:?}", c.buttons[0])
    };
    assert_eq!(
        again.call,
        Call::new("run.start", json!({"taskId": "t_1", "role": "leader"}))
    );
    assert_eq!(again.after.as_ref().map(|c| c.method), Some("ask.dismiss"));
    assert_eq!(c.buttons[1].act, Act::OpenTask("t_1".into()));

    // Words on a card of a run would go to that run, not to Captain.
    let d = data(vec![ask("a_1", Some("t_1"), "stuck", body)]);
    let c = card(&d, &d.loose_asks[0]);
    assert_eq!(labels(&c), "重试 · 打开任务 · 不处理");
}

#[test]
fn an_agent_that_ended_goes_on_in_its_own_conversation() {
    let body = "Nothing is moving \"主任务\" (t_1): its agent ended without handing it over. Let it go on where it stopped (`capi run send r_1 --text \"…\"`), or verify it if the work is there (`capi task verify t_1`).";
    let mut a = ask("a_1", Some("t_1"), "stuck", body);
    a.run_id = None;
    let d = data(vec![a.clone()]);
    let c = card(&d, &d.loose_asks[0]);
    assert_eq!(labels(&c), "重试 · 打开任务 · 告诉 Quoll… · 不处理");

    a.options = vec!["Go on".into()];
    let d = data(vec![a]);
    let c = card(&d, &d.loose_asks[0]);
    assert_eq!(labels(&c), "接着做 · 打开任务 · 告诉 Quoll… · 不处理");
    let Act::Call(go_on) = &c.buttons[0].act else {
        panic!("{:?}", c.buttons[0])
    };
    let answer = Call::new("ask.answer", json!({"id": "a_1", "text": "Go on"}));
    assert_eq!(go_on.call, answer);
}

const DIRTY: &str = "Task t_1 \"x\" passed verification. There is no PR host, so Quoll merges finished work into main itself, but /w has uncommitted changes, which Quoll never touches. Nothing is lost: the work is on the branch captain/t_1. New tasks start without it until it is in main. Commit or stash your changes, then run: git -C /w merge --no-edit captain/t_1";

/// In the real app (12/22) the person had cleared the way and the card had nothing to press.
#[test]
fn work_that_did_not_land_is_tried_again_with_a_button_or_its_command_copied() {
    let d = data(vec![ask("a_1", Some("t_1"), "event", DIRTY)]);
    let c = card(&d, &d.loose_asks[0]);
    assert_eq!(
        (c.label, labels(&c).as_str()),
        ("没能交付", "再试一次 · 复制命令 · 打开任务 · 不处理")
    );
    let Act::Call(again) = &c.buttons[0].act else {
        panic!("{:?}", c.buttons[0])
    };
    assert_eq!(
        again.call,
        Call::new("ask.answer", json!({"id": "a_1", "text": "Try again"}))
    );
    assert_eq!(
        c.buttons[1].act,
        Act::Copy("git -C /w merge --no-edit captain/t_1".into())
    );
}

#[test]
fn work_nobody_checked_is_delivered_with_a_button() {
    let body = "Task t_1 \"x\" was marked done without passing verification. Its commits are only on the branch captain/t_1, not in main.";
    for (offers, label) in [("Open the PR", "开 PR"), ("Merge it", "合入主分支")] {
        let mut a = ask("a_1", Some("t_1"), "event", body);
        a.options = vec![offers.into()];
        let d = data(vec![a]);
        let c = card(&d, &d.loose_asks[0]);
        assert_eq!(
            (c.label, labels(&c)),
            ("还没交付", format!("{label} · 打开任务 · 不处理"))
        );
        let Act::Call(deliver) = &c.buttons[0].act else {
            panic!("{:?}", c.buttons[0])
        };
        assert_eq!(
            deliver.call,
            Call::new("ask.answer", json!({"id": "a_1", "text": offers}))
        );
    }
}

#[test]
fn a_refused_browser_host_is_allowed_with_a_button_instead_of_typing_yes() {
    let body = "Allow agents to use the shared browser on example.com for this task tree? An agent was refused it: agents may act only on localhost and the tree's allowed hosts. Answer \"yes\" to allow it (as `capi browser allow t_1 example.com` would); anything else declines.";
    let d = data(vec![ask("a_1", Some("t_1"), "question", body)]);
    let c = card(&d, &d.loose_asks[0]);
    assert_eq!(
        (c.label, labels(&c).as_str()),
        ("要你允许", "允许 · 不允许")
    );
    let answers: Vec<_> = c
        .buttons
        .iter()
        .map(|b| match &b.act {
            Act::Call(s) => s.call.params["text"].clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(answers, [json!("yes"), json!("no")]);
}

#[test]
fn an_agents_question_says_who_asks() {
    let mut led = ask("a_1", Some("t_1"), "question", "One PR or four?");
    led.author = "run:r_1".into();
    let mut captains = ask("a_2", None, "question", "Which repo?");
    captains.author = "captain".into();
    captains.run_id = None;
    let mut d = data(vec![led, captains]);
    let labels = |d: &Data| cards(d).iter().map(|c| c.label).collect::<Vec<_>>();
    assert_eq!(labels(&d), ["问你", "Quoll 问你"]);
    d.runs.insert(
        "r_1".into(),
        Run {
            id: "r_1".into(),
            role: "leader".into(),
            ..Run::default()
        },
    );
    assert_eq!(labels(&d), ["负责人问你", "Quoll 问你"]);
}

#[test]
fn two_cards_go_somewhere_other_than_the_task() {
    let d = Data::default();
    let ask = |body: &str| Ask {
        id: "a_1".into(),
        kind: "stuck".into(),
        body: body.into(),
        ..Ask::default()
    };
    let c = card(
        &d,
        &ask("Sign in to the connector \"jira\" again. Its sign-in has expired."),
    );
    assert_eq!(c.buttons[0].act, Act::OpenConnectors);
    // Captain waits for this card to be closed, so "Dismiss" would say the opposite.
    let c = card(
        &d,
        &ask(
            "Claude ended right after it started on \"X\" (exit code 1), before it did anything.\nIt printed nothing.\nAgents on two tasks in a row ended like this. Quoll starts no other agent until one works.",
        ),
    );
    assert_eq!(c.buttons.len(), 1);
    let Act::Call(send) = &c.buttons[0].act else {
        panic!("no call")
    };
    assert_eq!(send.call.method, "ask.dismiss");
}

/// Its leader was gone, and the card still said to tell it (exploratory P62a, 12/23).
#[test]
fn a_main_task_whose_check_failed_can_be_checked_again_from_its_card() {
    let body = "Nothing is moving \"X\" (t_1): its check did not pass, and nobody took it up. The check said: No test\nHave what is missing done, then verify it again (`capi task verify t_1`).";
    let mut a = ask("a_1", Some("t_1"), "stuck", body);
    let shown = |a: &Ask| {
        let d = data(vec![a.clone()]);
        labels(&cards(&d)[0])
    };
    a.run_id = None;
    assert_eq!(shown(&a), "重新验收 · 打开任务 · 告诉 Quoll… · 不处理");
    a.run_id = Some("r_1".into());
    assert_eq!(shown(&a), "给它留话 · 重新验收 · 打开任务 · 不处理");
}

/// Real app, 12/23: headed "Verification failed", with a button to take the result.
#[test]
fn unread_work_is_not_called_failed_and_cannot_be_accepted() {
    let mut a = ask(
        "a_9",
        Some("t_1"),
        "verify_fail",
        "Verification of \"X\" fail:\nNothing was checked: /w/t_1 is on branch fix, not on captain/t_1. Only captain/t_1 is delivered. Leave it checked out.",
    );
    a.options = vec![verdict::ACCEPT.into()];
    let d = data(vec![a]);
    let c = &cards(&d)[0];
    assert_eq!(c.label, "没法验收");
    assert!(!c.buttons.iter().any(|b| b.label == "就这样接受"));
    assert!(!c.buttons.iter().any(|b| b.label == "看成果"));
    assert!(c.buttons.iter().any(|b| b.label == "重新验收"));
    assert!(!c.body.join("\n").contains("接受"), "{:?}", c.body);
}

/// Nothing asked for the pick (walk-through 12/23).
#[test]
fn an_eval_that_is_over_asks_for_a_pick_on_its_page() {
    let mut d = data(Vec::new());
    let row = picks::Row {
        id: "tr_1".into(),
        task_id: "t_2".into(),
        state: "done".into(),
        ended_at: None,
    };
    d.picks = vec![picks::ask(row)];
    let [c] = cards(&d).try_into().unwrap();
    assert_eq!((c.kind, labels(&c)), (Kind::PickVersion, "去选".into()));
    assert_eq!(c.buttons[0].act, Act::OpenEval("t_2".into()));
    assert_eq!(c.body.len(), 1);
    let n = d.node("t_2").unwrap();
    assert_eq!(Status::of(&d, n), Status::NeedsYou);
}

/// Luke 12/24: the card about a push that found no network left the next try to the person.
#[test]
fn a_card_about_the_network_says_that_captain_keeps_trying() {
    let failed = "Task t_2 \"子任务\" passed verification. Could not push captain/t_2 to origin: fatal: unable to access 'https://a.b/c.git/': Could not resolve host: a.b";
    let shown = |body: &str| {
        let d = data(vec![ask("a_1", Some("t_2"), "event", body)]);
        let c = card(&d, &d.loose_asks[0]);
        (c.body.join("\n"), c.details)
    };
    let (text, details) = shown(&format!(
        "{failed}\n{}",
        super::super::daemon_text::KEEPS_TRYING
    ));
    assert_eq!(
        text,
        "任务做完了，但代码没能推到 GitHub：连不上网络。Quoll 会继续自动重试，推上去后这张卡片会自己关掉。"
    );
    assert!(
        details.starts_with("fatal: unable") && !details.contains("keeps trying"),
        "{details}"
    );
    // Written before the product had its name of today, and still open.
    let old = super::super::daemon_text::KEEPS_TRYING.replacen("Quoll", concat!("Cap", "tain"), 1);
    let (text, _) = shown(&format!("{failed}\n{old}"));
    assert!(text.contains("继续自动重试"), "{text}");
    let (text, _) = shown(failed);
    assert!(!text.contains("继续"), "a card of an older daemon: {text}");
    // One sign-in sends every task that waits for it.
    let (text, _) = shown(&format!(
        "Task t_2 \"子任务\" passed verification. Pushed quoll/t_2, but gh could not open a PR: To get started with GitHub CLI, please run:  gh auth login\n{}",
        super::super::daemon_text::KEEPS_TRYING
    ));
    assert!(
        text.ends_with(
            "运行 gh auth login。登录后，Quoll 会自动交付所有做完的任务，这张卡片也会自己关掉。"
        ),
        "{text}"
    );
}

/// Exploratory round 126: the card said "npm install fails here." and folded the question away.
#[test]
fn a_question_that_quotes_an_error_is_shown_whole() {
    for asks in [
        "npm install fails here: error: EACCES. Tell me which cache folder I may use.",
        "It fails:\n```\nio.c:3: error: no pid_t\n```\nAdd the header, or drop Windows?",
    ] {
        let d = data(vec![ask("a_1", Some("t_2"), "question", asks)]);
        let c = card(&d, &d.loose_asks[0]);
        assert_eq!((c.body.join("\n").as_str(), c.details.as_str()), (asks, ""));
    }
}

/// Cards an older Captain left open: with the daemon's new sentence they turned English (12/24).
#[test]
fn a_card_from_before_an_update_still_has_words() {
    for old in [
        "The Quoll daemon stopped before run r_1 began, and starting it again failed (disk I/O error). Start it again.",
        "Run r_1 was starting when the Quoll daemon stopped; starting it failed. Start it again.",
    ] {
        let text = body(&ask("a", None, "interrupted", old), Kind::Interrupted).concat();
        assert!(text.contains("没能接着跑"), "{text}");
    }
}
