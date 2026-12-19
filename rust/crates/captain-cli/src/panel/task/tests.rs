use super::testing::{code, key, screen};
use super::*;
use crate::panel::buttons::Button;
use crate::panel::model::{Badges, Node};
use crossterm::event::KeyCode;
use serde_json::json;
use unicode_width::UnicodeWidthStr;

pub fn data() -> Data {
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
    root.child_count = 2;
    Data {
        nodes: vec![
            root,
            n("t_2", Some("t_1"), "写文章"),
            n("t_3", Some("t_1"), "配域名"),
            n("t_9", None, "别的任务"),
        ],
        loaded: true,
        connected: true,
        ..Data::default()
    }
}

/// A view that records what the frame hands it.
#[derive(Debug, Default)]
struct Probe {
    name: &'static str,
    replies: Vec<(String, Result<Value, String>)>,
    prompted: Vec<(String, String)>,
    changed: usize,
}

impl View for Probe {
    fn title(&self) -> &'static str {
        self.name
    }
    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        f.render_widget(
            Paragraph::new(format!("{} sel={}", self.name, cx.sel)),
            area,
        );
    }
    fn key(&mut self, k: &KeyEvent, _cx: &Cx<'_>) -> Effect {
        match k.code {
            KeyCode::Char('r') => Effect::Prompt {
                label: "改名".into(),
                tag: "rename".into(),
                initial: "旧".into(),
            },
            KeyCode::Char('f') => Effect::Fetch {
                tag: "doc".into(),
                method: "plan.get",
                params: json!({"id": "t_1"}),
            },
            KeyCode::Char('s') => Effect::Select("t_3".into()),
            KeyCode::Char('x') => Effect::Select("t_9".into()),
            _ => Effect::None,
        }
    }
    fn hints(&self, _cx: &Cx<'_>) -> Vec<String> {
        vec![format!("r 改名({})", self.name)]
    }
    fn buttons(&self, _cx: &Cx<'_>) -> Vec<Button> {
        vec![Button::ch("🔤", "改名", "r", 'r')]
    }
    fn changed(&mut self, _cx: &Cx<'_>) -> Effect {
        self.changed += 1;
        Effect::None
    }
    fn reply(&mut self, tag: &str, r: Result<Value, CaptainError>, _cx: &Cx<'_>) -> Effect {
        self.replies
            .push((tag.into(), r.map_err(|e| e.body.message)));
        Effect::None
    }
    fn prompted(&mut self, tag: &str, text: String, _cx: &Cx<'_>) -> Effect {
        self.prompted.push((tag.into(), text));
        Effect::None
    }
}

fn probe_page() -> Page {
    Page::with_views(
        "t_1".into(),
        vec![
            Box::new(Probe {
                name: "任务",
                ..Probe::default()
            }),
            Box::new(Probe {
                name: "plan",
                ..Probe::default()
            }),
        ],
    )
}

#[test]
fn top_bar_shows_tabs_title_and_progress_and_digits_switch() {
    let d = data();
    let mut p = probe_page();
    let out = screen(60, 6, |f| p.draw(f, &d));
    let top = out.lines().next().unwrap_or("");
    assert!(top.starts_with(" 🌳1 任务  📝2 plan "), "{top}");
    assert!(top.contains("上线个人博客"), "{top}");
    assert!(top.contains("1/3"), "{top}");
    assert!(out.contains("任务 sel=t_1"), "{out}");
    assert!(out.contains("r 改名(任务)  1–2 切换"), "{out}");
    p.key(&key('2'), &d);
    assert_eq!(p.tab, 1);
    let out = screen(60, 6, |f| p.draw(f, &d));
    assert!(out.contains("plan sel=t_1"), "{out}");
    // Clicking a tab label switches too.
    p.mouse(Mouse::Click, 2, 0, &d);
    assert_eq!(p.tab, 0);
    // 🏠 after the tabs goes Home.
    assert!(top.contains(" 📝2 plan  🏠主页 "), "{top}");
    assert_eq!(p.mouse(Mouse::Click, 22, 0, &d), vec![Out::Home]);
}

#[test]
fn selection_stays_in_the_tree_and_is_shared() {
    let d = data();
    let mut p = probe_page();
    p.key(&key('s'), &d);
    assert_eq!(p.sel(&d), "t_3");
    p.key(&key('2'), &d);
    assert!(screen(40, 5, |f| p.draw(f, &d)).contains("plan sel=t_3"));
    // A node of another tree is never selected.
    p.key(&key('x'), &d);
    assert_eq!(p.sel(&d), "t_1");
}

#[test]
fn prompt_hands_its_text_to_the_view_that_asked() {
    let d = data();
    let mut p = probe_page();
    p.key(&key('2'), &d);
    p.key(&key('r'), &d);
    // Digits are text while the prompt is open.
    p.key(&key('1'), &d);
    p.key(&code(KeyCode::Backspace), &d);
    p.key(&code(KeyCode::Backspace), &d);
    for c in "新名字".chars() {
        p.key(&key(c), &d);
    }
    let out = screen(40, 6, |f| p.draw(f, &d));
    assert!(out.contains("改名：新名字"), "{out}");
    assert!(out.contains("⏎ 确定  Esc 取消"), "{out}");
    p.key(&code(KeyCode::Enter), &d);
    assert_eq!(p.tab, 1);
    let s = format!("{:?}", p.views[1]);
    assert!(s.contains("(\"rename\", \"新名字\")"), "{s}");
}

#[test]
fn fetch_answers_go_back_to_the_view() {
    let d = data();
    let mut p = probe_page();
    let out = p.key(&key('f'), &d);
    let [
        Out::Call {
            label: None,
            method: "plan.get",
            reply: Some((0, tag)),
            ..
        },
    ] = out.as_slice()
    else {
        panic!("{out:?}")
    };
    p.reply(0, tag, Ok(json!({"ok": 1})), &d);
    let s = format!("{:?}", p.views[0]);
    assert!(s.contains("\"doc\""), "{s}");
}

#[test]
fn changes_reach_every_view_and_esc_clears_notices() {
    let d = data();
    let mut p = probe_page();
    p.changed(&d);
    assert_eq!(format!("{:?}", p.views).matches("changed: 1").count(), 2);
    p.notice = Some(Notice {
        lines: vec!["x".into()],
        error: true,
    });
    p.key(&code(KeyCode::Esc), &d);
    assert_eq!(p.notice, None);
}

#[test]
fn missing_root_says_so() {
    let d = data();
    let mut p = Page::new("t_404".into());
    assert!(screen(50, 5, |f| p.draw(f, &d)).contains("找不到任务 t_404"));
}

#[test]
fn progress_bar_rounds_up() {
    let d = data();
    assert_eq!(progress_text(&d.nodes[0]), " · ██░░░ 1/3");
    assert_eq!(progress_text(&d.nodes[1]), "");
}

#[test]
fn buttons_send_their_key_and_a_prompt_brings_its_own() {
    let d = data();
    let mut p = probe_page();
    let out = screen(60, 10, |f| p.draw(f, &d));
    let bar = out.lines().nth(8).unwrap_or("");
    assert!(bar.starts_with("[🔤 改名 r]"), "{out}");
    // A page too short for a bar keeps its rows; the keys still work.
    assert!(!screen(60, 6, |f| p.draw(f, &d)).contains("[🔤"));
    screen(60, 10, |f| p.draw(f, &d));
    p.mouse(Mouse::Click, 1, 8, &d);
    let out = screen(60, 10, |f| p.draw(f, &d));
    assert!(out.contains("改名：旧"), "{out}");
    assert!(out.contains("[✅ 确定 ⏎] [❌ 取消 Esc]"), "{out}");
    // ❌ cancels the prompt like Esc.
    let col = u16::try_from("[✅ 确定 ⏎] ".width()).unwrap_or(0) + 1;
    p.mouse(Mouse::Click, col, 8, &d);
    assert!(!screen(60, 10, |f| p.draw(f, &d)).contains("改名："));
    // Off the buttons, nothing happens.
    p.mouse(Mouse::Click, 40, 8, &d);
    assert!(!screen(60, 10, |f| p.draw(f, &d)).contains("改名："));
}
