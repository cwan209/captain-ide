//! Cards about work that stands still, and the buttons that move it on.

use super::*;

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
