use super::*;
use crate::store::model::{Dep, Reshaped, Verdict};
use crate::views::task::fixtures::{get, tree, with_run};

#[test]
fn meta_lists_verdict_phase_run_and_where_it_works() {
    let mut d = tree();
    d.nodes[0].repo = Some("/Users/x/repos/captain".into());
    d.nodes[0].badges.done = 1;
    d.nodes[0].badges.total = 3;
    d.nodes[0].model = Some("opus".into());
    d.nodes[0].effort = Some("high".into());
    // Progress is a tile now, not part of the grey line.
    assert_eq!(meta(&d, get(&d, "t_1")), "opus · high");
    let repo = |id: &str| detail(&d, get(&d, id)).repo;
    assert_eq!(repo("t_1").as_deref(), Some("仓库 captain"));
    assert_eq!(repo("t_3"), None);
    let t = &detail(&d, get(&d, "t_1")).tiles;
    assert_eq!(
        (t[0].value.as_str(), t[0].label.as_str()),
        ("0/2", "子任务完成"),
        "of its own subtasks, not of every level"
    );
    d.nodes[3].verdict = Some(Verdict {
        stage: "commands".into(),
        result: "fail".into(),
        passed: Some(1),
        total: Some(3),
    });
    with_run(&mut d, "t_3", "r_1", "sonnet");
    // The verdict has its own line: the meta line does not repeat it.
    assert_eq!(meta(&d, get(&d, "t_3")), "");
    let x = detail(&d, get(&d, "t_3"));
    assert_eq!(x.evidence, Some((Evidence::Bad, "没过 1/3".into())));
    assert_eq!(x.judged_by.as_deref(), Some("检查命令"));
    // The run is the terminal's head, not a tile.
    assert!(x.tiles.is_empty());
}

#[test]
fn a_running_check_hides_the_old_verdict() {
    let mut d = tree();
    d.nodes[3].verdict = Some(Verdict {
        stage: "acceptance".into(),
        result: "pass".into(),
        passed: Some(2),
        total: Some(2),
    });
    let ev = detail(&d, get(&d, "t_3")).evidence;
    assert_eq!(ev, Some((Evidence::Pass, "通过 2/2".into())));
    with_run(&mut d, "t_9", "r_v", "haiku");
    if let Some(r) = d.runs.get_mut("r_v") {
        r.role = "verifier".into();
        r.task_id = Some("t_3".into());
    }
    let x = detail(&d, get(&d, "t_3"));
    assert_eq!(x.evidence, Some((Evidence::Checking, "验收中…".into())));
    // The status says 验收中; the meta line adds no second word for it.
    assert!(!meta(&d, get(&d, "t_3")).contains('中'));
    assert!(x.judged_by.is_none());
    // Once it ended, the verdict line names it.
    if let Some(r) = d.runs.get_mut("r_v") {
        r.state = "exited".into();
        r.ended_at = Some("2026-12-21T06:00:00Z".into());
    }
    let x = detail(&d, get(&d, "t_3"));
    assert_eq!(x.judged_by.as_deref(), Some("验收者 haiku"));
}

#[test]
fn a_void_ask_turns_pass_into_bad() {
    let mut d = tree();
    d.nodes[3].verdict = Some(Verdict {
        result: "pass".into(),
        ..Verdict::default()
    });
    d.loose_asks.push(Ask {
        task_id: Some("t_3".into()),
        state: "open".into(),
        body: "the worktree changed during the check, so the verdict is void.".into(),
        ..Ask::default()
    });
    let ev = detail(&d, get(&d, "t_3")).evidence;
    assert_eq!(ev.map(|e| e.0), Some(Evidence::Bad));
}

#[test]
fn deps_wave_run_cost_and_text() {
    let mut d = tree();
    d.deps.push(Dep {
        blocker_id: "t_3".into(),
        blocked_id: "t_2".into(),
        ..Default::default()
    });
    d.nodes[1].wave = Some(1);
    d.nodes[1].on_critical_path = true;
    d.nodes[1].brief = "  做这个\n".into();
    d.nodes[1].badges.cost_usd = 0.25;
    d.nodes[1].badges.own_cost_usd = 0.05;
    with_run(&mut d, "t_2", "r_1", "opus");
    if let Some(r) = d.runs.get_mut("r_1") {
        r.taken_over = true;
    }
    let x = detail(&d, get(&d, "t_2"));
    let titles = |r: &[TaskRef]| {
        r.iter()
            .map(|r| (r.id.clone(), r.title.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(titles(&x.waits), [("t_3".to_owned(), "任务t_3".to_owned())]);
    assert!(x.holds.is_empty());
    assert_eq!(
        titles(&detail(&d, get(&d, "t_3")).holds),
        [("t_2".to_owned(), "任务t_2".to_owned())]
    );
    // Work that starts after a merge waits on, also for a task that is done.
    d.deps[0].until_merged = Some(true);
    d.nodes[3].intent = "done".into();
    assert_eq!(
        titles(&detail(&d, get(&d, "t_2")).waits),
        [("t_3".to_owned(), "任务t_3（合并后开始）".to_owned())]
    );
    // The batch joins the meta line; the cost is a tile, said once.
    assert_eq!(x.meta, "批次 2 · 关键路径");
    let tile = |id: &str| {
        x.tiles
            .iter()
            .find(|t| t.id == id)
            .map(|t| (t.value.clone(), t.label.clone()))
    };
    assert_eq!(
        tile("detail-tile-cost"),
        Some(("$0.25".into(), "本节点 $0.050".into()))
    );
    assert_eq!(tile("detail-tile-run"), None);
    assert_eq!(x.brief, "做这个");
    // The root has no batch even when the scheduler gave it one.
    d.nodes[0].wave = Some(0);
    assert!(!detail(&d, get(&d, "t_1")).meta.contains("批次"));
}

#[test]
fn long_texts_fold() {
    assert_eq!(line_chars(280.0), 18);
    assert_eq!(line_chars(640.0), 44);
    assert_eq!(line_chars(100.0), 12);
    assert!(!is_long("做这个", 4, 18));
    assert!(!is_long("a\nb\nc\nd\ne", 4, 18));
    assert!(is_long("a\nb\nc\nd\ne\nf", 4, 18));
    assert!(!is_long(&"字".repeat(90), 4, 18));
    assert!(is_long(&"字".repeat(91), 4, 18));
    assert!(!is_long(&"字".repeat(80), 4, 44));
    assert_eq!(
        folded(&"saves both tags ".repeat(9), 4, 7),
        "saves both tags saves both…"
    );
    assert_eq!(folded("a\nb\nc\nd\ne", 4, 18), "a\nb\nc\nd…");
    assert_eq!(folded(&"字".repeat(80), 4, 18).chars().count(), 73);
}

#[test]
fn a_fold_never_leaves_half_a_code_span() {
    let text = "1. ok\n2. 可以按 `python3 -m notes search milk --tag home` 查";
    assert_eq!(super::folded(text, 2, 12), "1. ok\n2. 可以按…");
}

#[test]
fn a_verdict_from_before_a_reopening_reads_as_the_last_rounds() {
    let pass = Some((Evidence::Pass, "通过 1/1".to_owned()));
    let (kind, text) = from_last_round(pass).unwrap_or_else(|| unreachable!());
    assert_eq!(kind, Evidence::Old);
    assert_eq!(text, "上一轮：通过 1/1（之后重新打开了）");
    // A check running now is this round's.
    let checking = Some((Evidence::Checking, "验收中…".to_owned()));
    assert_eq!(from_last_round(checking.clone()), checking);
    assert_eq!(from_last_round(None), None);
}

#[test]
fn a_finished_task_is_waited_for_no_more() {
    let mut d = tree();
    d.deps.push(Dep {
        blocker_id: "t_3".into(),
        blocked_id: "t_2".into(),
        ..Default::default()
    });
    let ids = |r: &[TaskRef]| r.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
    for over in ["done", "cancelled"] {
        for n in d.nodes.iter_mut().filter(|n| n.id == "t_3") {
            n.intent = over.into();
        }
        let (first, then) = (detail(&d, get(&d, "t_3")), detail(&d, get(&d, "t_2")));
        assert!(then.waits.is_empty() && first.holds.is_empty(), "{over}");
        assert_eq!(ids(&then.before), ["t_3"], "{over}");
        assert_eq!(ids(&first.after), ["t_2"], "{over}");
    }
}

#[test]
fn a_change_of_size_says_what_and_why() {
    let mut d = tree();
    let one = |how: &str, title: &str, why: &str| Reshaped {
        how: how.into(),
        title: title.into(),
        why: why.into(),
        ..Reshaped::default()
    };
    d.nodes[3].reshaped = vec![
        one("split_into", "导出 PDF", "能和列表同时做"),
        one("merged", "空页面提示", "两分钟的事"),
        one("renamed", "x", "y"),
        Reshaped {
            task_id: "t_1".into(),
            ..one("split_from", "旧名字", "太长")
        },
    ];
    assert_eq!(
        detail(&d, get(&d, "t_3")).reshaped,
        [
            "拆出「导出 PDF」：能和列表同时做".to_owned(),
            "并入了「空页面提示」：两分钟的事".to_owned(),
            format!("拆自「{}」：太长", get(&d, "t_1").title),
        ]
    );
}

#[test]
fn the_brief_leaves_out_what_only_agents_read() {
    let mut d = tree();
    d.nodes[3].brief = "能导出。\n\n## For the agent\n\n用 `x.py`".into();
    assert_eq!(detail(&d, get(&d, "t_3")).brief, "能导出。");
}
