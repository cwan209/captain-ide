#[test]
fn captain_line_breaks_between_parts() {
    let parts: Vec<String> = ["captain 💤", "opus", "checkpoint 刚刚"]
        .iter()
        .map(|p| (*p).to_owned())
        .collect();
    assert_eq!(
        super::pack(&parts, 32),
        ["captain 💤 · opus", "checkpoint 刚刚"]
    );
    assert_eq!(
        super::pack(&parts, 80),
        ["captain 💤 · opus · checkpoint 刚刚"]
    );
}

use super::*;
use crate::panel::model::{Badges, Node};
use captain_protocol::ErrorCode;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

#[test]
fn double_click_opens_the_task_and_leaves_its_tree_as_it_was() {
    let d = data();
    let mut s = Sidebar::default();
    let row = |s: &mut Sidebar, label: &str| {
        let out = screen(s, &d, 32, 8);
        let y = out.lines().position(|l| l.contains(label));
        u16::try_from(y.unwrap_or_default()).unwrap_or_default()
    };
    let t0 = Instant::now();
    let ms = |n: u64| t0 + std::time::Duration::from_millis(n);
    let y = row(&mut s, "上线个人博客");
    assert_eq!(s.click(&d, y, t0), Effect::None);
    assert_eq!(s.click(&d, y, ms(150)), Effect::OpenTask("t_1".into()));
    assert!(
        screen(&mut s, &d, 32, 8).contains("写文章"),
        "the current task's tree stays unfolded"
    );
    // Clicks apart still select, then fold or unfold.
    assert_eq!(s.click(&d, y, ms(1000)), Effect::None);
    assert!(!screen(&mut s, &d, 32, 8).contains("写文章"));
    // A double click on the selected task opens it and keeps it folded.
    assert_eq!(s.click(&d, y, ms(2000)), Effect::None);
    assert_eq!(s.click(&d, y, ms(2100)), Effect::OpenTask("t_1".into()));
    assert!(!screen(&mut s, &d, 32, 8).contains("写文章"));
    // Two quick clicks on different rows are two selections.
    let other = row(&mut s, "Fix CI");
    assert_eq!(s.click(&d, other, ms(3000)), Effect::None);
    assert_eq!(s.click(&d, y, ms(3100)), Effect::None);
    assert_eq!(s.selected(&d).map(|n| n.id.as_str()), Some("t_1"));
}

#[test]
fn the_current_main_task_shows_its_subtasks() {
    let d = data();
    let mut s = Sidebar::default();
    // Before any pick, the first task is the current one.
    assert!(screen(&mut s, &d, 32, 8).contains("写文章"));
    // Down into its subtask keeps the tree open; down again to the next main task folds it.
    s.key(&d, &Key::Down);
    assert_eq!(s.selected(&d).map(|n| n.id.as_str()), Some("t_2"));
    assert!(screen(&mut s, &d, 32, 8).contains("写文章"));
    s.key(&d, &Key::Down);
    assert_eq!(s.selected(&d).map(|n| n.id.as_str()), Some("t_3"));
    assert!(!screen(&mut s, &d, 32, 8).contains("写文章"));
    // Back on it, it unfolds again; ← folds it and it stays folded while current; → reopens.
    s.key(&d, &Key::Up);
    assert_eq!(s.selected(&d).map(|n| n.id.as_str()), Some("t_1"));
    assert!(screen(&mut s, &d, 32, 8).contains("写文章"));
    s.key(&d, &Key::Left);
    assert!(!screen(&mut s, &d, 32, 8).contains("写文章"));
    s.key(&d, &Key::Right);
    assert!(screen(&mut s, &d, 32, 8).contains("写文章"));
    // Moving on folds it back up, even after it was unfolded by hand: only one tree is open.
    s.key(&d, &Key::Down);
    s.key(&d, &Key::Down);
    assert_eq!(s.selected(&d).map(|n| n.id.as_str()), Some("t_3"));
    assert!(!screen(&mut s, &d, 32, 8).contains("写文章"));
    // A hand fold is forgotten too: back on it, it is open again.
    s.key(&d, &Key::Up);
    s.key(&d, &Key::Left);
    s.key(&d, &Key::Down);
    s.key(&d, &Key::Up);
    assert_eq!(s.selected(&d).map(|n| n.id.as_str()), Some("t_1"));
    assert!(screen(&mut s, &d, 32, 8).contains("写文章"));
}

fn data() -> Data {
    let n = |id: &str, parent: Option<&str>, title: &str| Node {
        id: id.into(),
        title: title.into(),
        parent_id: parent.map(Into::into),
        display_state: "todo".into(),
        intent: "todo".into(),
        version: 2,
        ..Node::default()
    };
    let mut root = n("t_1", None, "上线个人博客");
    root.badges = Badges {
        done: 1,
        total: 3,
        ..Badges::default()
    };
    Data {
        nodes: vec![
            root,
            n("t_2", Some("t_1"), "写文章"),
            n("t_3", None, "Fix CI"),
        ],
        loaded: true,
        connected: true,
        ..Data::default()
    }
}

#[test]
fn an_offline_notice_goes_once_connected_again() {
    let mut d = data();
    let mut s = Sidebar::default();
    let e = CaptainError::new(ErrorCode::DaemonUnavailable, "not connected to captaind");
    s.notice = Some(Notice {
        lines: error_lines("归档", &e),
        error: true,
    });
    d.connected = false;
    s.notifications(&d);
    assert!(s.notice.is_some());
    d.connected = true;
    s.notifications(&d);
    assert_eq!(s.notice, None);
}

#[test]
fn asks_rows_take_the_cursor_and_a_click_and_say_their_kinds() {
    use crate::panel::model::{Ask, AskTree};
    let mut d = data();
    let ask = |id: &str, task: &str, kind: &str, body: &str| Ask {
        id: id.into(),
        task_id: Some(task.into()),
        kind: kind.into(),
        body: body.into(),
        state: "open".into(),
        ..Ask::default()
    };
    d.ask_trees = vec![AskTree {
        root_id: "t_1".into(),
        title: "上线个人博客".into(),
        asks: vec![
            ask("a_1", "t_2", "permission", "写 notes 外的文件"),
            ask("a_2", "t_2", "question", "用哪个域名？"),
        ],
    }];
    let mut s = Sidebar::default();
    let out = screen(&mut s, &d, 50, 14);
    assert!(out.contains("🙋 等你 2 · 权限 1 · 提问 1"), "{out}");
    // ↓ past the last task goes into the list; ⏎ opens the ask's tree on its card (#263).
    for _ in 0..3 {
        s.key(&d, &Key::Down);
    }
    let out = screen(&mut s, &d, 50, 14);
    assert!(out.contains("⏎ 去处理"), "{out}");
    assert_eq!(s.key(&d, &Key::Enter), Effect::OpenAsk("t_2".into()));
    s.key(&d, &Key::Down);
    assert_eq!(s.ask_sel.as_deref(), Some("a_2"));
    s.key(&d, &Key::Up);
    s.key(&d, &Key::Up);
    assert_eq!(s.ask_sel, None);
    // A click on a 🙋 row opens it in one go.
    screen(&mut s, &d, 50, 14);
    let (y, _) = s.ask_hits[1].clone();
    assert_eq!(
        s.click(&d, y, std::time::Instant::now()),
        Effect::OpenAsk("t_2".into())
    );
    assert_eq!(s.ask_sel.as_deref(), Some("a_2"));
}

fn screen(side: &mut Sidebar, data: &Data, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| side.draw(f, data)).unwrap();
    let buf = term.backend().buffer().clone();
    (0..h)
        .map(|y| {
            let mut line = String::new();
            let mut x = 0;
            while x < w {
                let sym = buf[(x, y)].symbol();
                line.push_str(sym);
                // A wide glyph's second cell is padding.
                x += u16::try_from(sym.width().max(1)).unwrap();
            }
            line.trim_end().to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// #261: the title showed "未连接 captaind is not", the English error cut at 32 columns.
#[test]
fn lost_daemon_says_so_in_chinese_and_shows_the_whole_error() {
    let mut d = data();
    d.connected = false;
    d.error = Some("captaind is not running (no socket)".into());
    let mut s = Sidebar::default();
    let out = screen(&mut s, &d, 32, 14);
    assert!(out.contains("未连接，重试中…"), "{out}");
    assert!(
        !out.lines().next().unwrap_or("").contains("is not"),
        "{out}"
    );
    assert!(
        out.contains("is not running"),
        "full error in the notice: {out}"
    );
}

#[test]
fn lists_top_level_tasks_with_progress_and_keys() {
    let d = data();
    let mut s = Sidebar::default();
    let out = screen(&mut s, &d, 32, 8);
    assert!(out.contains("主任务"), "{out}");
    assert!(out.contains("上线个人博客"), "{out}");
    assert!(out.contains("1/3"), "{out}");
    assert!(
        out.contains("写文章"),
        "the current task is unfolded: {out}"
    );
    assert!(out.contains("m 操作"), "{out}");
    s.key(&d, &Key::Left);
    assert!(!screen(&mut s, &d, 32, 8).contains("写文章"));
    s.key(&d, &Key::Right);
    assert!(screen(&mut s, &d, 32, 8).contains("写文章"));
}

#[test]
fn menu_marks_done_with_the_current_version() {
    let d = data();
    let mut s = Sidebar::default();
    assert_eq!(s.key(&d, &Key::Char('m')), Effect::None);
    s.key(&d, &Key::Down);
    let Effect::Call { method, params, .. } = s.key(&d, &Key::Enter) else {
        panic!("expected a call")
    };
    assert_eq!(method, "task.update");
    assert_eq!(params["expectVersion"], 2);
    assert_eq!(params["patch"]["intent"], "done");
}

#[test]
fn delete_needs_a_second_press() {
    let d = data();
    let mut s = Sidebar::default();
    s.key(&d, &Key::Char('m'));
    for _ in 0..5 {
        s.key(&d, &Key::Down);
    }
    assert_eq!(s.key(&d, &Key::Enter), Effect::None);
    assert!(s.notice.as_ref().unwrap().lines[0].contains("再按一次"));
    let Effect::Call {
        method, confirmed, ..
    } = s.key(&d, &Key::Enter)
    else {
        panic!("expected a call")
    };
    assert_eq!((method, confirmed), ("task.delete", true));
}

#[test]
fn uncommitted_work_is_explained_with_the_way_forward() {
    let e = CaptainError::new(
        ErrorCode::Forbidden,
        "1 worktree(s) have uncommitted changes: /w/t_1",
    )
    .with_hint("commit or stash them, or pass --force to remove them anyway")
    .with_data(serde_json::json!({"dirtyWorktrees": [{"path": "/w/t_1", "files": ["notes.md"]}]}));
    let lines = error_lines("归档「A」", &e);
    let all = lines.join("\n");
    assert!(all.contains("1 个工作区有没提交的改动"), "{all}");
    assert!(all.contains("notes.md（/w/t_1）"), "{all}");
    assert!(all.contains("归档，丢弃没提交的改动"), "{all}");
    assert!(!all.contains("--force"), "{all}");
}

#[test]
fn refused_approval_lists_every_missing_field() {
    let e = CaptainError::new(ErrorCode::Validation, "9 leaves are not ready").with_data(
        json!({"issues": [
            {"path": "写文章", "message": "missing brief"},
            {"path": "配域名", "message": "missing acceptance"}
        ]}),
    );
    let lines = error_lines("批准", &e);
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[1], "· 写文章：missing brief");
    let mut s = Sidebar {
        notice: Some(Notice { lines, error: true }),
        ..Sidebar::default()
    };
    let out = screen(&mut s, &data(), 24, 14);
    assert!(out.contains("acceptance"), "wraps, never cut: {out}");
}

#[test]
fn fit_cuts_wide_text_by_cells() {
    assert_eq!(fit("上线个人博客", 7), "上线个…");
    assert_eq!(fit("abc", 3), "abc");
}

#[test]
fn a_main_task_shows_what_its_tree_asks_and_what_failed() {
    let mut d = data();
    if let Some(root) = d.nodes.first_mut() {
        root.badges.asks_for_user = 2;
        root.badges.failed = 1;
    }
    let mut s = Sidebar::default();
    let out = screen(&mut s, &d, 40, 8);
    let row = out
        .lines()
        .find(|l| l.contains("上线个人博客"))
        .unwrap_or("");
    assert!(row.contains("🙋2 ❌1 1/3"), "{row}");
    // A task with nothing to show keeps a clean row.
    let other = out.lines().find(|l| l.contains("Fix CI")).unwrap_or("");
    assert!(!other.contains('🙋') && !other.contains('❌'), "{other}");
}

#[test]
fn bracket_reaches_an_ask_with_no_task() {
    use crate::panel::model::Ask;
    // #413: Captain's GitHub ask belongs to no task; `]` said 没有等你的事 with it listed.
    let mut d = data();
    d.loose_asks = vec![Ask {
        id: "a_9".into(),
        kind: "permission".into(),
        body: "New GitHub repository: …".into(),
        state: "open".into(),
        ..Ask::default()
    }];
    let mut s = Sidebar::default();
    assert_eq!(s.key(&d, &Key::Char(']')), Effect::Answer("a_9".into()));
    d.loose_asks.clear();
    assert_eq!(s.key(&d, &Key::Char(']')), Effect::None);
    assert!(s.notice.is_some());
}
