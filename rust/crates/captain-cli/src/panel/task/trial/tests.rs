use super::super::testing::{code, key, screen};
use super::super::tests::data;
use super::*;
use crate::panel::model::Data;
use crate::panel::sidebar::Notice;

fn presets() -> Value {
    json!({
        "defaultPreset": "quick",
        "presets": {
            "quick": {"variants": ["opus:high", "sonnet:high", "sonnet:medium"],
                      "verifier": "sonnet", "budgetUsd": 5},
            "cheap": {"variants": ["sonnet:medium", "haiku:high"], "verifier": "sonnet",
                      "budgetUsd": 2}
        },
        "dailyBudgetUsd": 30, "agentMaxBudgetUsd": 5, "spentTodayUsd": 4, "remainingUsd": 26
    })
}

fn shown() -> Value {
    json!({
        "trial": "tr_0193aaaa00007000800000000000beef", "task": "t_2", "state": "done",
        "budgetUsd": 6, "spentUsd": 4.12, "verifier": "sonnet",
        "variants": [
            {"variant": 1, "model": "opus", "effort": "high", "run": "r_51",
             "outcome": "finished",
             "verify": {"commands": "pass", "verdict": "pass", "passed": 12, "total": 12},
             "costUsd": 2.31, "durationSec": 840, "turns": 23, "asks": 0,
             "diff": {"files": 6, "insertions": 210, "deletions": 34},
             "branch": "captain/t_2-try-1"},
            {"variant": 2, "model": "sonnet", "effort": "high", "run": "r_52",
             "outcome": "finished",
             "verify": {"commands": "pass", "verdict": "pass", "passed": 12, "total": 12},
             "costUsd": 0.94, "durationSec": 610, "turns": 31, "asks": 1,
             "diff": {"files": 5, "insertions": 180, "deletions": 30},
             "branch": "captain/t_2-try-2"},
            {"variant": 3, "model": "haiku", "effort": null, "run": "r_53",
             "outcome": "over_budget", "verify": null, "costUsd": 0.87,
             "durationSec": 45, "turns": 9, "asks": 0, "diff": null, "branch": null}
        ],
        "pickedVariant": null, "pickReason": null
    })
}

fn cx<'a>(d: &'a Data, sel: &'static str) -> Cx<'a> {
    Cx {
        data: d,
        root: "t_1",
        sel,
    }
}

/// Loads presets and one finished trial for `t_2`, as the daemon would answer.
fn loaded(v: &mut TrialTab, c: &Cx<'_>) {
    v.reply("presets", Ok(presets()), c);
    let e = v.reply(
        "list:t_2",
        Ok(
            json!({"items": [{"id": "tr_0193aaaa00007000800000000000beef",
                              "state": "done"}]}),
        ),
        c,
    );
    let Effect::Fetch { tag, method, .. } = e else {
        panic!("show")
    };
    assert_eq!(method, "trial.show");
    v.reply(&tag, Ok(shown()), c);
}

#[test]
fn a_leaf_with_no_trial_offers_eval_and_a_parent_refuses() {
    let d = data();
    let mut v = TrialTab::default();
    let leaf = cx(&d, "t_2");
    let Effect::Many(fetches) = v.changed(&leaf) else {
        panic!("fetches")
    };
    let methods: Vec<_> = fetches
        .iter()
        .filter_map(|e| match e {
            Effect::Fetch { method, .. } => Some(*method),
            _ => None,
        })
        .collect();
    assert_eq!(methods, ["trial.presets", "trial.list"]);
    v.reply("presets", Ok(presets()), &leaf);
    v.reply("list:t_2", Ok(json!({"items": []})), &leaf);
    let s = screen(70, 12, |f| v.draw(f, f.area(), &leaf));
    assert!(s.contains("还没跑过试验"), "{s}");
    assert!(s.contains("e 用「quick」跑"), "{s}");

    let parent = cx(&d, "t_1");
    let s = screen(70, 12, |f| v.draw(f, f.area(), &parent));
    // A parent lists its leaves to pick: ↓ then e selects that leaf and launches there.
    assert!(s.contains("选一个") && s.contains("▸ ⚪ 写文章"), "{s}");
    v.key(&code(KeyCode::Down), &parent);
    let s = screen(70, 12, |f| v.draw(f, f.area(), &parent));
    assert!(s.contains("▸ ⚪ 配域名"), "{s}");
    let Effect::Many(e) = v.key(&key('e'), &parent) else {
        panic!("e on a parent should pick a leaf");
    };
    assert_eq!(e[0], Effect::Select("t_3".into()));
    assert!(matches!(&e[1], Effect::Open { cmd, .. } if cmd == "eval"));
}

#[test]
fn eval_shows_the_estimate_first_then_starts() {
    let d = data();
    let ctx = cx(&d, "t_2");
    let mut v = TrialTab::default();
    v.reply("presets", Ok(presets()), &ctx);
    let Effect::Preview {
        tag,
        method,
        params,
    } = v.key(&key('e'), &ctx)
    else {
        panic!("estimate")
    };
    assert_eq!((tag.as_str(), method), ("estimate", "trial.start"));
    assert_eq!(params, json!({"taskId": "t_2", "preset": "quick"}));
    // Nothing starts before the estimate is in.
    assert_eq!(v.key(&code(KeyCode::Enter), &ctx), Effect::None);
    v.reply(
        "estimate",
        Ok(json!({"trial": null, "ask": null, "estimate":
            {"perVariantUsd": [1.2, 1.2, 1.2], "totalUsd": 3.6, "samples": 7, "basis": "history"}})),
        &ctx,
    );
    let s = screen(80, 16, |f| v.draw(f, f.area(), &ctx));
    assert!(s.contains("预设 quick"), "{s}");
    assert!(s.contains("预估  ~$3.60"), "{s}");
    assert!(s.contains("按历史 7 次"), "{s}");
    assert!(s.contains("各变体 ~$1.20 / ~$1.20 / ~$1.20"), "{s}");
    assert!(s.contains("还剩 $26.00"), "{s}");
    assert!(s.contains("⏎ 开始"), "{s}");
    let Effect::Call {
        method,
        params,
        then,
        ..
    } = v.key(&code(KeyCode::Enter), &ctx)
    else {
        panic!("start")
    };
    assert_eq!(method, "trial.start");
    assert_eq!(params, json!({"taskId": "t_2", "preset": "quick"}));
    assert_eq!(then.as_deref(), Some("started"));
}

#[test]
fn over_budget_or_over_today_is_refused_before_the_daemon() {
    let d = data();
    let ctx = cx(&d, "t_2");
    let mut v = TrialTab::default();
    let mut p = presets();
    p["remainingUsd"] = json!(1.5);
    v.reply("presets", Ok(p), &ctx);
    v.key(&key('e'), &ctx);
    v.reply(
        "estimate",
        Ok(
            json!({"estimate": {"perVariantUsd": [null, null, null], "totalUsd": null, "samples": 0,
                               "basis": "none"}}),
        ),
        &ctx,
    );
    let s = screen(80, 16, |f| v.draw(f, f.area(), &ctx));
    assert!(s.contains("只剩 $1.50，这次要 $5.00，不跑"), "{s}");
    assert!(s.contains("没有历史数据，估不了"), "{s}");
    assert!(!s.contains("⏎ 开始"), "{s}");
    assert_eq!(v.key(&code(KeyCode::Enter), &ctx), Effect::None);
    v.key(&code(KeyCode::Esc), &ctx);

    // The estimate itself over the preset's budget.
    v.reply("presets", Ok(presets()), &ctx);
    v.key(&key('e'), &ctx);
    v.reply(
        "estimate",
        Ok(
            json!({"estimate": {"perVariantUsd": [2.5, 2.5, 2.5], "totalUsd": 7.5, "samples": 3,
                               "basis": "history"}}),
        ),
        &ctx,
    );
    let s = screen(80, 16, |f| v.draw(f, f.area(), &ctx));
    assert!(s.contains("超过预算 $5.00"), "{s}");

    // The daemon's daily cap (§21.4, exit 7) says what is left.
    v.key(&code(KeyCode::Esc), &ctx);
    v.key(&key('e'), &ctx);
    let mut err = CaptainError::new(ErrorCode::Validation, "daily trial budget spent");
    err.body.data = Some(json!({"reason": "daily_budget", "remainingUsd": 0.2}));
    v.reply("estimate", Err(err), &ctx);
    let s = screen(80, 16, |f| v.draw(f, f.area(), &ctx));
    assert!(s.contains("24 小时内的实验额度用完了（还剩 $0.20）"), "{s}");
}

#[test]
fn other_preset_and_custom_variants() {
    let d = data();
    let ctx = cx(&d, "t_2");
    let mut v = TrialTab::default();
    v.reply("presets", Ok(presets()), &ctx);
    v.key(&key('p'), &ctx);
    let s = screen(80, 12, |f| v.draw(f, f.area(), &ctx));
    assert!(s.contains("quick（默认）"), "{s}");
    assert!(s.contains("cheap  sonnet:medium haiku:high  $2.00"), "{s}");
    // The default first, then the others, then custom.
    v.key(&key('j'), &ctx);
    let Effect::Preview { params, .. } = v.key(&code(KeyCode::Enter), &ctx) else {
        panic!("cheap")
    };
    assert_eq!(params["preset"], json!("cheap"));
    v.key(&code(KeyCode::Esc), &ctx);

    let Effect::Prompt { tag, initial, .. } = v.key(&key('E'), &ctx) else {
        panic!("variants")
    };
    assert_eq!(initial, "opus:high,sonnet:high,sonnet:medium");
    assert!(matches!(
        v.prompted(&tag, "a,b,c,d,e".into(), &ctx),
        Effect::Notice(Notice { error: true, .. })
    ));
    v.key(&key('E'), &ctx);
    let Effect::Prompt { tag, initial, .. } =
        v.prompted("variants", "opus:high, sonnet:medium".into(), &ctx)
    else {
        panic!("verifier")
    };
    assert_eq!((tag.as_str(), initial.as_str()), ("verifier", "sonnet"));
    let Effect::Prompt { tag, initial, .. } = v.prompted("verifier", "haiku".into(), &ctx) else {
        panic!("budget")
    };
    assert_eq!((tag.as_str(), initial.as_str()), ("budget", "5"));
    let Effect::Preview { params, .. } = v.prompted("budget", "$3".into(), &ctx) else {
        panic!("estimate")
    };
    assert_eq!(
        params,
        json!({"taskId": "t_2", "variants": ["opus:high", "sonnet:medium"],
               "verifier": "haiku", "budgetUsd": 3.0})
    );
}

#[test]
fn variants_side_by_side_pick_with_a_reason_and_diff_two() {
    let d = data();
    let ctx = cx(&d, "t_2");
    let mut v = TrialTab::default();
    loaded(&mut v, &ctx);
    let s = screen(90, 20, |f| v.draw(f, f.area(), &ctx));
    assert!(s.contains("tr_0000beef · 跑完了，待选"), "{s}");
    assert!(s.contains("花了 $4.12 / 预算 $6.00"), "{s}");
    assert!(s.contains("opus:high"), "{s}");
    assert!(s.contains("通过 12/12"), "{s}");
    assert!(s.contains("$0.94"), "{s}");
    assert!(s.contains("14m"), "{s}");
    assert!(s.contains("6f +210 −34"), "{s}");
    assert!(s.contains("超预算"), "{s}");
    assert!(s.contains("分支  captain/t_2-try-1"), "{s}");

    // ⏎: variant 1 against its base.
    let Effect::Fetch {
        method,
        params,
        tag,
    } = v.key(&code(KeyCode::Enter), &ctx)
    else {
        panic!("diff")
    };
    assert_eq!(method, "trial.diff");
    assert_eq!(
        params,
        json!({"trialId": "tr_0193aaaa00007000800000000000beef", "a": 1})
    );
    let Effect::Overlay { title, diff, .. } = v.reply(
        &tag,
        Ok(json!({"patch": "+x\n-y", "truncated": false})),
        &ctx,
    ) else {
        panic!("overlay")
    };
    assert_eq!((title.as_str(), diff), ("diff #1", true));

    // v on 1, v on 2: the two against each other.
    v.key(&key('v'), &ctx);
    v.key(&key('j'), &ctx);
    let Effect::Fetch { params, .. } = v.key(&key('v'), &ctx) else {
        panic!("diff two")
    };
    assert_eq!(params["a"], json!(1));
    assert_eq!(params["b"], json!(2));

    // Variant 2 is the cheapest that passed: the reason is offered.
    let s = screen(90, 20, |f| v.draw(f, f.area(), &ctx));
    assert!(s.contains("验收全过里最便宜的"), "{s}");
    let Effect::Prompt { tag, initial, .. } = v.key(&key('*'), &ctx) else {
        panic!("reason")
    };
    assert_eq!(initial, "验收全过里最便宜的");
    assert!(matches!(
        v.prompted(&tag, "  ".into(), &ctx),
        Effect::Notice(Notice { error: true, .. })
    ));
    let Effect::Call {
        method,
        params,
        confirmed,
        ..
    } = v.prompted(&tag, "测试全过、成本最低".into(), &ctx)
    else {
        panic!("pick")
    };
    assert_eq!(method, "trial.pick");
    assert!(confirmed);
    assert_eq!(
        params,
        json!({"trialId": "tr_0193aaaa00007000800000000000beef", "variant": 2,
               "reason": "测试全过、成本最低"})
    );
}

#[test]
fn a_running_trial_stops_on_the_second_s_and_cannot_be_picked() {
    let d = data();
    let ctx = cx(&d, "t_2");
    let mut v = TrialTab::default();
    loaded(&mut v, &ctx);
    let mut t = shown();
    t["state"] = json!("running");
    v.reply("show:x", Ok(t), &ctx);
    assert!(matches!(
        v.key(&key('*'), &ctx),
        Effect::Notice(Notice { error: true, .. })
    ));
    assert!(matches!(
        v.key(&key('s'), &ctx),
        Effect::Notice(Notice { error: true, .. })
    ));
    let Effect::Call { method, .. } = v.key(&key('s'), &ctx) else {
        panic!("stop")
    };
    assert_eq!(method, "trial.stop");
    // Any other key in between disarms it.
    v.key(&key('s'), &ctx);
    v.key(&key('j'), &ctx);
    assert!(matches!(v.key(&key('s'), &ctx), Effect::Notice(_)));
}

#[test]
fn a_picked_trial_shows_why() {
    let d = data();
    let ctx = cx(&d, "t_2");
    let mut v = TrialTab::default();
    loaded(&mut v, &ctx);
    let mut t = shown();
    t["state"] = json!("picked");
    t["pickedVariant"] = json!(2);
    t["pickReason"] = json!("测试全过、成本最低");
    v.reply("show:x", Ok(t), &ctx);
    let s = screen(90, 20, |f| v.draw(f, f.area(), &ctx));
    assert!(s.contains("★ 选了 #2：测试全过、成本最低"), "{s}");
    assert!(s.contains("已选"), "{s}");
    // The picked variant's work now lives on the task's branch, not its try branch.
    let _ = v.key(&key('j'), &ctx);
    let s = screen(90, 24, |f| v.draw(f, f.area(), &ctx));
    assert!(
        s.contains("分支  captain/t_2（已选，原 captain/t_2-try-2）"),
        "{s}"
    );
    let _ = v.key(&key('k'), &ctx);
    let s = screen(90, 24, |f| v.draw(f, f.area(), &ctx));
    assert!(s.contains("分支  captain/t_2-try-1"), "{s}");
}

#[test]
fn small_estimates_add_up_in_cents() {
    let d = data();
    let ctx = cx(&d, "t_2");
    let mut v = TrialTab::default();
    v.reply("presets", Ok(presets()), &ctx);
    let _ = v.key(&key('e'), &ctx);
    v.reply(
        "estimate",
        Ok(json!({"trial": null, "ask": null, "estimate":
            {"perVariantUsd": [0.05, 0.05, 0.05], "totalUsd": 0.15, "samples": 2, "basis": "history"}})),
        &ctx,
    );
    let s = screen(90, 16, |f| v.draw(f, f.area(), &ctx));
    assert!(
        s.contains("预估  ~$0.15（各变体 ~$0.05 / ~$0.05 / ~$0.05"),
        "{s}"
    );
}

#[test]
fn picked_branch_is_the_task_branch() {
    assert_eq!(
        draw::picked_branch("captain/t_2-try-3"),
        Some("captain/t_2")
    );
    assert_eq!(draw::picked_branch("captain/t_2"), None);
    assert_eq!(draw::picked_branch("captain/t_2-try-"), None);
}

#[test]
fn a_diff_without_a_whole_patch_is_read_file_by_file() {
    let d = data();
    let ctx = cx(&d, "t_2");
    let mut v = TrialTab::default();
    loaded(&mut v, &ctx);
    let Effect::Fetch { tag, .. } = v.key(&code(KeyCode::Enter), &ctx) else {
        panic!("diff")
    };
    let files = json!({"patch": null, "truncated": false, "files": [
        {"path": "work.txt", "status": "added", "additions": 1, "deletions": 0},
        {"path": "guard.txt", "status": "added", "additions": 2, "deletions": 0}]});
    let Effect::Many(reads) = v.reply(&tag, Ok(files), &ctx) else {
        panic!("reads")
    };
    let paths: Vec<Value> = reads
        .iter()
        .filter_map(|e| match e {
            Effect::Fetch { params, .. } => Some(params["path"].clone()),
            _ => None,
        })
        .collect();
    assert_eq!(paths, [json!("work.txt"), json!("guard.txt")]);
    // Answers come in any order; the overlay waits for both, in file order.
    assert_eq!(
        v.reply("part:1", Ok(json!({"patch": "+guard"})), &ctx),
        Effect::None
    );
    let Effect::Overlay { title, lines, .. } =
        v.reply("part:0", Ok(json!({"patch": "+hello"})), &ctx)
    else {
        panic!("overlay")
    };
    assert_eq!(title, "diff #1");
    assert_eq!(
        lines,
        [
            "work.txt  +1 −0",
            "guard.txt  +2 −0",
            "",
            "+hello",
            "+guard"
        ]
    );
}

#[test]
fn short_ids_and_durations() {
    assert_eq!(short("tr_0193aaaa00007000800000000000beef"), "tr_0000beef");
    assert_eq!(duration(Some(45.0)), "45s");
    assert_eq!(duration(Some(840.0)), "14m");
    assert_eq!(duration(Some(3900.0)), "1h05");
    assert_eq!(duration(None), "—");
    assert_eq!(
        split_variants("opus:high，sonnet:medium  haiku"),
        ["opus:high", "sonnet:medium", "haiku"]
    );
}

#[test]
fn the_agent_pane_follows_the_cursor_variant() {
    let d = data();
    let ctx = cx(&d, "t_2");
    let mut v = TrialTab::default();
    assert_eq!(v.agent_run(&ctx), None);
    loaded(&mut v, &ctx);
    assert_eq!(v.agent_run(&ctx).as_deref(), Some("r_51"));
    let _ = v.key(&key('j'), &ctx);
    assert_eq!(v.agent_run(&ctx).as_deref(), Some("r_52"));
}

#[test]
fn a_worker_that_ended_shows_before_its_verdict() {
    let d = data();
    let ctx = cx(&d, "t_2");
    let mut v = TrialTab::default();
    loaded(&mut v, &ctx);
    let mut t = shown();
    t["state"] = json!("running");
    t["variants"][1]["outcome"] = json!("running");
    t["variants"][1]["verify"] = json!(null);
    v.reply("show:x", Ok(t), &ctx);
    let s = screen(110, 20, |f| v.draw(f, f.area(), &ctx));
    let row = s
        .lines()
        .find(|l| l.contains("sonnet:high"))
        .unwrap_or_default();
    assert!(
        row.contains("跑完") && row.contains("验收中…") && row.contains("$0.94"),
        "{s}"
    );
}

#[test]
fn a_change_while_a_fetch_is_out_fetches_again_when_it_is_answered() {
    let d = data();
    let ctx = cx(&d, "t_2");
    let mut v = TrialTab::default();
    // The first change fetches; a second one while that is out only marks the task.
    let Effect::Many(first) = v.changed(&ctx) else {
        panic!("many")
    };
    assert!(
        first
            .iter()
            .any(|e| matches!(e, Effect::Fetch { tag, .. } if tag == "list:t_2"))
    );
    let Effect::Many(second) = v.changed(&ctx) else {
        panic!("many")
    };
    assert!(
        !second
            .iter()
            .any(|e| matches!(e, Effect::Fetch { tag, .. } if tag == "list:t_2"))
    );
    // The answer comes: the marked change is fetched now, not lost.
    let again = v.reply("show:x", Ok(shown()), &ctx);
    assert!(
        matches!(&again, Effect::Fetch { tag, .. } if tag == "list:t_2"),
        "{again:?}"
    );
    // Answered and nothing pending: the next change fetches at once.
    assert_eq!(v.reply("show:x", Ok(shown()), &ctx), Effect::None);
}
