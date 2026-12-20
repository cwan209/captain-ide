use super::super::Mouse;
use super::super::testing::{code, key, screen};
use super::super::{Out, Page, tests::data};
use super::helpers::from_line;
use super::*;
use crate::panel::model::{Dep, Run, Verdict};
use captain_protocol::{CaptainError, ErrorCode};
use crossterm::event::KeyCode;
use serde_json::Value;
use unicode_width::UnicodeWidthStr;

fn page() -> Page {
    Page::new("t_1".into())
}

fn calls(out: &[Out]) -> Vec<(&'static str, Value)> {
    out.iter()
        .filter_map(|o| match o {
            Out::Call { method, params, .. } => Some((*method, params.clone())),
            _ => None,
        })
        .collect()
}

fn reply_tag(out: &[Out]) -> String {
    out.iter()
        .find_map(|o| match o {
            Out::Call {
                reply: Some((_, t)),
                ..
            } => Some(t.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

fn row_of(s: &str, text: &str) -> u16 {
    let Some(y) = s.lines().position(|l| l.contains(text)) else {
        panic!("no {text}: {s}")
    };
    u16::try_from(y).unwrap_or(0)
}

#[test]
fn the_keyboard_moves_to_the_agent_pane_only_once_the_take_over_is_confirmed() {
    let d = data();
    let mut p = page();
    let ok = Ok(serde_json::json!({}));
    let out = p.reply(0, super::super::asks::TAKEN_OVER, ok, &d);
    assert!(out.iter().any(|o| matches!(o, Out::FocusAgent)));
    let err = CaptainError::new(ErrorCode::Validation, "no live terminal");
    let out = p.reply(0, super::super::asks::TAKEN_OVER, Err(err), &d);
    assert!(!out.iter().any(|o| matches!(o, Out::FocusAgent)));
}

#[test]
fn i_opens_a_message_line_for_the_selected_node() {
    let d = data();
    let mut p = page();
    screen(60, 30, |f| p.draw(f, &d));
    p.key(&key('i'), &d);
    for c in "先导入".chars() {
        p.key(&key(c), &d);
    }
    let s = screen(60, 30, |f| p.draw(f, &d));
    assert!(s.contains("先导入"), "{s}");
}

#[test]
fn tree_lists_the_root_and_children_and_moves() {
    let d = data();
    let mut p = page();
    let out = screen(40, 12, |f| p.draw(f, &d));
    assert!(out.contains("上线个人博客"), "{out}");
    assert!(out.contains("写文章"), "{out}");
    assert!(!out.contains("别的任务"), "{out}");
    assert!(out.contains("m 操作"), "{out}");
    p.key(&key('j'), &d);
    assert_eq!(p.sel(&d), "t_2");
    p.key(&code(KeyCode::Down), &d);
    assert_eq!(p.sel(&d), "t_3");
    p.key(&code(KeyCode::Left), &d);
    assert_eq!(p.sel(&d), "t_1");
    p.key(&code(KeyCode::Left), &d);
    assert!(!screen(40, 12, |f| p.draw(f, &d)).contains("写文章"));
}

#[test]
fn click_selects_double_click_goes_to_the_agent_right_click_opens_the_menu() {
    let d = data();
    let mut p = page();
    let s = screen(60, 30, |f| p.draw(f, &d));
    let y = row_of(&s, "配域名");
    p.mouse(Mouse::Click, 5, y, &d);
    assert_eq!(p.sel(&d), "t_3");
    assert_eq!(p.mouse(Mouse::Double, 5, y, &d), vec![Out::FocusAgent]);
    p.mouse(Mouse::Right, 5, y, &d);
    let s = screen(60, 30, |f| p.draw(f, &d));
    assert!(s.contains("启动 run"), "{s}");
    let o = p.mouse(Mouse::Click, 8, row_of(&s, "标为完成"), &d);
    assert_eq!(calls(&o)[0].0, "task.update");
    assert_eq!(calls(&o)[0].1["patch"]["intent"], "done");
    assert_eq!(calls(&o)[0].1["id"], "t_3");
}

#[test]
fn size_presses_queue_and_step_from_what_was_written() {
    let d = data();
    let mut p = page();
    let o = p.key(&key('s'), &d);
    assert_eq!(calls(&o)[0].1["patch"]["size"], "S");
    assert_eq!(calls(&o)[0].1["expectVersion"], 2);
    // The second press waits for the first.
    assert!(p.key(&key('s'), &d).is_empty());
    let o = p.reply(
        0,
        &reply_tag(&o),
        Ok(json!({"task": {"id": "t_1", "version": 3, "size": "S"}})),
        &d,
    );
    assert_eq!(calls(&o)[0].1["patch"]["size"], "M");
    assert_eq!(calls(&o)[0].1["expectVersion"], 3);
    assert!(screen(60, 20, |f| p.draw(f, &d)).contains("大小 → S"));
}

#[test]
fn a_conflict_says_reload_and_retry() {
    let d = data();
    let mut p = page();
    let o = p.key(&key('o'), &d);
    assert_eq!(calls(&o)[0].1["patch"]["model"], "haiku");
    let e = CaptainError::new(ErrorCode::Conflict, "version");
    p.reply(0, &reply_tag(&o), Err(e), &d);
    assert!(screen(60, 20, |f| p.draw(f, &d)).contains("刚被别处改过"));
    // Not stuck in flight: the next press goes out.
    assert_eq!(calls(&p.key(&key('o'), &d)).len(), 1);
}

#[test]
fn move_refuses_under_itself_then_moves() {
    let mut d = data();
    d.nodes.insert(
        2,
        Node {
            id: "t_4".into(),
            title: "写文章一".into(),
            parent_id: Some("t_2".into()),
            ..Node::default()
        },
    );
    let mut p = page();
    p.key(&key('j'), &d); // 写文章
    p.key(&key('M'), &d);
    p.key(&key('j'), &d); // 写文章一
    p.key(&key('M'), &d);
    assert!(screen(60, 20, |f| p.draw(f, &d)).contains("不能把「写文章」移到它自己下面"));
    p.key(&code(KeyCode::Esc), &d);
    p.key(&key('j'), &d); // 配域名
    let o = p.key(&key('M'), &d);
    assert_eq!(calls(&o)[0].0, "task.move");
    assert_eq!(calls(&o)[0].1["newParentId"], "t_3");
}

#[test]
fn dependency_marks_adds_and_removes_and_shows() {
    let mut d = data();
    let mut p = page();
    p.key(&key('j'), &d);
    p.key(&key('b'), &d);
    assert!(screen(60, 20, |f| p.draw(f, &d)).contains("📌 写文章"));
    p.key(&key('j'), &d);
    let o = p.key(&key('b'), &d);
    assert_eq!(calls(&o)[0].0, "task.addDep");
    let e = CaptainError::new(ErrorCode::Validation, "would deadlock the tree");
    p.reply(0, &reply_tag(&o), Err(e), &d);
    let s = screen(60, 20, |f| p.draw(f, &d));
    assert!(s.contains("加不了：会卡死"), "{s}");
    assert!(s.contains("📌 写文章"), "mark stays: {s}");
    p.key(&code(KeyCode::Esc), &d); // notice
    p.key(&code(KeyCode::Esc), &d); // mark
    assert!(!screen(60, 20, |f| p.draw(f, &d)).contains("📌"));
    d.deps.push(Dep {
        blocker_id: "t_2".into(),
        blocked_id: "t_3".into(),
    });
    assert!(screen(60, 20, |f| p.draw(f, &d)).contains("⇠ 等 写文章"));
    p.key(&key('k'), &d);
    p.key(&key('b'), &d);
    p.key(&key('j'), &d);
    assert_eq!(calls(&p.key(&key('b'), &d))[0].0, "task.removeDep");
}

#[test]
fn d_twice_deletes_a_draft_and_archives_what_was_approved() {
    let mut d = data();
    for n in &mut d.nodes {
        n.phase = "draft".into();
    }
    let mut p = page();
    p.key(&key('j'), &d);
    assert!(p.key(&key('d'), &d).is_empty());
    assert!(screen(60, 20, |f| p.draw(f, &d)).contains("再按一次 d 删掉「写文章」"));
    assert_eq!(calls(&p.key(&key('d'), &d))[0].0, "task.delete");
    d.nodes[1].phase = "approved".into();
    p.key(&key('d'), &d);
    // Anything else in between disarms it.
    p.key(&key('x'), &d);
    assert!(p.key(&key('d'), &d).is_empty());
    assert_eq!(calls(&p.key(&key('d'), &d))[0].0, "task.archive");
}

#[test]
fn menu_hides_runs_on_a_draft_and_delete_asks_twice() {
    let mut d = data();
    d.nodes[0].phase = "draft".into();
    let mut p = page();
    p.key(&key('m'), &d);
    let s = screen(60, 30, |f| p.draw(f, &d));
    assert!(!s.contains("启动 run"), "{s}");
    assert!(!s.contains("验收（跑 verifier）"), "{s}");
    assert!(s.contains("加子任务…"), "{s}");
    for _ in 0..20 {
        p.key(&code(KeyCode::Down), &d);
    }
    let o = p.key(&code(KeyCode::Enter), &d);
    assert!(matches!(
        &o[..],
        [Out::Call {
            dry_run: true,
            method: "task.delete",
            ..
        }]
    ));
    assert!(screen(60, 30, |f| p.draw(f, &d)).contains("再按 enter 确认彻底删除"));
    let o = p.key(&code(KeyCode::Enter), &d);
    assert!(matches!(
        &o[..],
        [Out::Call {
            dry_run: false,
            confirmed: true,
            method: "task.delete",
            ..
        }]
    ));
}

#[test]
fn eval_opens_the_trial_tab_on_a_leaf_and_is_greyed_on_a_parent() {
    let d = data();
    let mut p = page();
    // The root has children: Eval says why it can't.
    p.key(&key('m'), &d);
    let s = screen(60, 30, |f| p.draw(f, &d));
    for _ in row_of(&s, "启动 run")..row_of(&s, "Eval（模型试验）…") {
        p.key(&code(KeyCode::Down), &d);
    }
    p.key(&code(KeyCode::Enter), &d);
    assert!(p.notice.as_ref().is_some_and(|n| n.error), "{:?}", p.notice);
    assert_eq!(p.tab, 0);
    p.key(&code(KeyCode::Esc), &d);
    p.key(&code(KeyCode::Esc), &d);
    // A leaf: the trial tab opens on it and asks for the estimate once presets are in.
    p.key(&key('j'), &d);
    p.key(&key('m'), &d);
    let s = screen(60, 30, |f| p.draw(f, &d));
    for _ in row_of(&s, "启动 run")..row_of(&s, "Eval（模型试验）…") {
        p.key(&code(KeyCode::Down), &d);
    }
    let out = p.key(&code(KeyCode::Enter), &d);
    assert_eq!(p.views[p.tab].title(), super::super::trial::TITLE);
    assert_eq!(p.sel(&d), "t_2");
    assert!(
        calls(&out).iter().any(|(m, _)| *m == "trial.presets"),
        "{out:?}"
    );
}

#[test]
fn a_menu_taller_than_the_page_goes_into_two_columns() {
    let d = data();
    let mut p = page();
    p.key(&key('m'), &d);
    // The page above the agent's terminal is short: every item still shows, 删除 too.
    let s = screen(80, 16, |f| p.draw(f, &d));
    assert!(s.contains("删除…"), "{s}");
    assert!(s.contains("启动 run"), "{s}");
    let row = row_of(&s, "删除…");
    let col = s
        .lines()
        .nth(usize::from(row))
        .and_then(|l| l.find("删除…"))
        .map_or(0, |b| {
            s.lines().nth(usize::from(row)).unwrap_or("")[..b].width()
        });
    // A click on it reaches the item in the second column.
    p.mouse(Mouse::Click, u16::try_from(col).unwrap_or(0) + 1, row, &d);
    assert!(
        p.notice
            .as_ref()
            .is_some_and(|n| n.lines.iter().any(|l| l.contains("彻底删除"))),
        "{:?}",
        p.notice
    );
}

#[test]
fn brief_keeps_line_breaks_through_the_prompt() {
    let d = data();
    let mut p = page();
    p.key(&key('m'), &d);
    down_to(&mut p, &d, "改 brief…");
    p.key(&code(KeyCode::Enter), &d);
    for c in "line one".chars() {
        p.key(&key(c), &d);
    }
    p.key(
        &KeyEvent::new(KeyCode::Enter, crossterm::event::KeyModifiers::ALT),
        &d,
    );
    for c in "line two".chars() {
        p.key(&key(c), &d);
    }
    let o = p.key(&code(KeyCode::Enter), &d);
    assert_eq!(calls(&o)[0].1["patch"]["brief"], "line one\nline two");
    assert_eq!(calls(&o)[0].1["expectVersion"], 2);
}

#[test]
fn delete_with_a_live_run_stops_it_first() {
    let mut d = data();
    d.nodes[1].current_run_id = Some("r_1".into());
    d.runs.insert(
        "r_1".into(),
        Run {
            id: "r_1".into(),
            task_id: Some("t_2".into()),
            state: "running".into(),
            ..Run::default()
        },
    );
    let mut p = page();
    p.key(&key('j'), &d);
    p.key(&key('m'), &d);
    for _ in 0..20 {
        p.key(&code(KeyCode::Down), &d);
    }
    p.key(&code(KeyCode::Enter), &d);
    assert!(screen(60, 30, |f| p.draw(f, &d)).contains("先停掉 1 个 run"));
    let o = p.key(&code(KeyCode::Enter), &d);
    assert_eq!(calls(&o)[0].0, "run.stop");
    let o = p.reply(0, &reply_tag(&o), Ok(json!({})), &d);
    assert_eq!(calls(&o)[0].0, "task.delete");
}

#[test]
fn detail_shows_meta_verdict_cost_brief_and_a_running_check() {
    let mut d = data();
    let n = &mut d.nodes[0];
    n.brief = "do it".into();
    n.acceptance = "it works".into();
    n.size = Some("M".into());
    n.model = Some("haiku".into());
    n.effort = Some("low".into());
    n.verdict = Some(Verdict {
        stage: "verifier".into(),
        result: "pass".into(),
        passed: Some(2),
        total: Some(2),
    });
    n.badges.cost_usd = 0.25;
    n.badges.own_cost_usd = 0.05;
    let mut p = page();
    let s = screen(80, 30, |f| p.draw(f, &d));
    assert!(s.contains("证据 PASS 2/2"), "{s}");
    assert!(s.contains("haiku · low · 大小 M"), "{s}");
    assert!(
        s.contains("花费 $0.25（本节点 $0.050，其余是子任务）"),
        "{s}"
    );
    assert!(s.contains("完成条件"), "{s}");
    d.runs.insert(
        "r_v".into(),
        Run {
            id: "r_v".into(),
            task_id: Some("t_1".into()),
            role: "verifier".into(),
            state: "running".into(),
            ..Run::default()
        },
    );
    let s = screen(80, 30, |f| p.draw(f, &d));
    assert!(s.contains("🔍 检查中…"), "{s}");
    assert!(!s.contains("PASS 2/2"), "old verdict hidden: {s}");
}

fn with_run(state: &str) -> Data {
    let mut d = data();
    d.nodes[1].current_run_id = Some("r_1".into());
    d.runs.insert(
        "r_1".into(),
        Run {
            id: "r_1".into(),
            task_id: Some("t_2".into()),
            state: state.into(),
            model: "opus".into(),
            ..Run::default()
        },
    );
    d
}

/// m on 写文章, then Down to the item whose label contains `label`.
fn menu_on(p: &mut Page, d: &Data, label: &str) {
    p.key(&key('j'), d);
    p.key(&key('m'), d);
    down_to(p, d, label);
}

/// Down in the open menu until its ▸ is on `label` (group names sit between items).
fn down_to(p: &mut Page, d: &Data, label: &str) {
    for _ in 0..30 {
        let s = screen(60, 30, |f| p.draw(f, d));
        if s.lines()
            .any(|l| l.contains('▸') && l.contains(label) && l.contains('│'))
        {
            return;
        }
        p.key(&code(KeyCode::Down), d);
    }
    panic!("menu never reached {label}");
}

#[test]
fn rerun_does_not_offer_to_stop_an_interrupted_run() {
    for (state, stops) in [("working", true), ("interrupted", false), ("exited", false)] {
        let d = with_run(state);
        let mut p = page();
        menu_on(&mut p, &d, "换模型重跑…");
        p.key(&code(KeyCode::Enter), &d);
        let s = screen(60, 30, |f| p.draw(f, &d));
        assert!(s.contains("用这个模型重跑"), "{state}: {s}");
        assert_eq!(s.contains("停掉现在的 run"), stops, "{state}: {s}");
        let o = p.key(&code(KeyCode::Enter), &d);
        let want = if stops { "run.stop" } else { "run.start" };
        assert_eq!(calls(&o)[0].0, want, "{state}");
    }
}

#[test]
fn rerun_on_a_done_task_reopens_it_first() {
    let mut d = with_run("exited");
    d.nodes[1].intent = "done".into();
    let mut p = page();
    menu_on(&mut p, &d, "换模型重跑…");
    p.key(&code(KeyCode::Enter), &d);
    let s = screen(60, 30, |f| p.draw(f, &d));
    assert!(s.contains("重新打开，用这个模型重跑"), "{s}");
    let o = p.key(&code(KeyCode::Enter), &d);
    let c = calls(&o);
    assert_eq!(c[0].0, "task.update");
    assert_eq!(c[0].1["patch"], json!({"intent": "todo", "model": "opus"}));
    assert_eq!(reply_tag(&o), "rerun:t_2:opus");
}

#[test]
fn stopping_and_cancelling_from_the_menu_ask_twice() {
    let d = with_run("working");
    for (label, method) in [("停止 run", "run.stop"), ("取消任务", "task.update")] {
        let mut p = page();
        menu_on(&mut p, &d, label);
        let o = p.key(&code(KeyCode::Enter), &d);
        assert!(calls(&o).is_empty(), "{label}");
        let s = screen(60, 30, |f| p.draw(f, &d));
        assert!(s.contains("再按 enter"), "{label}: {s}");
        let o = p.key(&code(KeyCode::Enter), &d);
        assert_eq!(calls(&o)[0].0, method, "{label}");
    }
}

#[test]
fn a_run_ending_between_the_two_presses_keeps_the_question_armed() {
    let live = with_run("working");
    let mut p = page();
    menu_on(&mut p, &live, "取消任务");
    assert!(calls(&p.key(&code(KeyCode::Enter), &live)).is_empty());
    // The run ends (a verifier finishing): 停止 run turns into 启动 run.
    let ended = with_run("exited");
    p.changed(&ended);
    let _ = screen(60, 30, |f| p.draw(f, &ended));
    let o = p.key(&code(KeyCode::Enter), &ended);
    assert_eq!(calls(&o)[0].0, "task.update");
    assert_eq!(calls(&o)[0].1["patch"]["intent"], "cancelled");
    // A run that starts in between asks again: the first press did not warn about it.
    let idle = with_run("exited");
    let mut p = page();
    menu_on(&mut p, &idle, "取消任务");
    p.key(&code(KeyCode::Enter), &idle);
    let _ = screen(60, 30, |f| p.draw(f, &live));
    assert!(calls(&p.key(&code(KeyCode::Enter), &live)).is_empty());
}

#[test]
fn stray_typing_on_the_page_starts_and_stops_nothing() {
    let d = with_run("working");
    let mut p = page();
    p.key(&key('j'), &d);
    // Text meant for the agent: a space no longer opens the menu, a stray letter closes it,
    // and t only asks.
    let mut out = Vec::new();
    for c in "make it so then test ".chars() {
        out.extend(p.key(&key(c), &d));
    }
    out.extend(p.key(&code(KeyCode::Enter), &d));
    let methods: Vec<&str> = calls(&out).iter().map(|c| c.0).collect();
    assert!(
        methods.iter().all(|m| !matches!(
            *m,
            "run.stop" | "run.start" | "task.verify" | "task.delete" | "task.archive"
        )),
        "{methods:?}"
    );
    assert!(!screen(60, 30, |f| p.draw(f, &d)).contains("停止 run"));
}

#[test]
fn t_twice_starts_the_verifier() {
    let d = data();
    let mut p = page();
    p.key(&key('j'), &d);
    assert!(calls(&p.key(&key('t'), &d)).is_empty());
    assert!(screen(60, 30, |f| p.draw(f, &d)).contains("再按一次 t"));
    assert_eq!(calls(&p.key(&key('t'), &d))[0].0, "task.verify");
}

#[test]
fn small_helpers() {
    assert_eq!(next_in(&SIZES, None), Some("S"));
    assert_eq!(next_in(&SIZES, Some("L")), None);
    assert_eq!(next_in(&MODELS, Some("claude-x")), Some("haiku"));
    assert_eq!(from_line(&to_line("a\nb")), "a\nb");
    assert_eq!(usd(0.25, false), "$0.25");
    assert_eq!(usd(0.012, true), "~$0.012");
}

#[test]
fn esc_closes_what_is_open_first_then_goes_home() {
    let d = data();
    let mut p = page();
    p.key(&key('m'), &d);
    assert!(screen(60, 20, |f| p.draw(f, &d)).contains("换模型重跑"));
    assert!(
        p.key(&code(KeyCode::Esc), &d).is_empty(),
        "closes the menu only"
    );
    assert!(!screen(60, 20, |f| p.draw(f, &d)).contains("换模型重跑"));
    p.key(&key('j'), &d);
    p.key(&key('b'), &d);
    assert!(screen(60, 20, |f| p.draw(f, &d)).contains("📌 写文章"));
    // Each Esc closes one thing: the 已标记 notice, the mark, the 已取消标记 notice.
    for _ in 0..3 {
        assert!(p.key(&code(KeyCode::Esc), &d).is_empty());
    }
    assert!(!screen(60, 20, |f| p.draw(f, &d)).contains("📌"));
    assert_eq!(p.key(&code(KeyCode::Esc), &d), vec![Out::Home]);
}
