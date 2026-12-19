use super::layout::{BOX_H, Layout, Row, TRUNK};
use crate::panel::model::{Badges, Data, Dep, Node};
use crate::panel::task::testing::{code, key, screen};
use crate::panel::task::{Mouse, Page};
use crossterm::event::KeyCode;

fn row(id: &str, depth: usize) -> Row {
    Row {
        id: id.into(),
        depth,
    }
}

#[test]
fn a_parent_sits_level_with_its_first_child_and_each_leaf_takes_a_band() {
    let rows = [row("r", 0), row("a", 1), row("a1", 2), row("b", 1)];
    let l = Layout::new(&rows, &[], 200);
    let at: Vec<(u16, u16)> = l.boxes.iter().map(|b| (b.x, b.y)).collect();
    let w = l.box_w;
    assert_eq!(w, 30);
    let c1 = w + TRUNK;
    assert_eq!(at, vec![(0, 0), (c1, 0), (2 * c1, 0), (c1, BOX_H)]);
    assert_eq!(l.height, 2 * BOX_H);
    assert_eq!(l.width, 3 * w + 2 * TRUNK);
    assert_eq!(l.boxes.first().map(|b| b.kids.clone()), Some(vec![1, 3]));
}

#[test]
fn boxes_shrink_to_fit_then_stop_at_the_minimum() {
    let rows = [row("r", 0), row("a", 1), row("b", 2)];
    assert_eq!(Layout::new(&rows, &[], 80).box_w, (80 - 2 * TRUNK) / 3);
    assert_eq!(Layout::new(&rows, &[], 30).box_w, super::MIN_BOX_W);
}

#[test]
fn dependencies_in_one_column_get_lanes_and_overlapping_ones_get_their_own() {
    let rows = [row("r", 0), row("a", 1), row("b", 1), row("c", 1)];
    let deps = [
        ("a".to_owned(), "b".to_owned()),
        ("b".to_owned(), "c".to_owned()),
        ("a".to_owned(), "c".to_owned()),
        // Across columns: not drawn as a line.
        ("r".to_owned(), "c".to_owned()),
    ];
    let l = Layout::new(&rows, &deps, 200);
    assert_eq!(l.deps.len(), 3);
    let xs: Vec<u16> = l.deps.iter().map(|d| d.x).collect();
    let base = l.box_w + TRUNK + l.box_w + 1;
    // a→b and b→c share an end row, so they don't share a track; a→c goes outside.
    assert_eq!(xs, vec![base, base + 1, base + 2]);
}

fn demo() -> Data {
    let n = |id: &str, parent: Option<&str>, title: &str, state: &str| Node {
        id: id.into(),
        title: title.into(),
        parent_id: parent.map(Into::into),
        display_state: state.into(),
        intent: state.into(),
        version: 1,
        ..Node::default()
    };
    let mut root = n("t_1", None, "上线个人博客", "running");
    root.badges = Badges {
        done: 2,
        total: 5,
        cost_usd: 1.25,
        ..Badges::default()
    };
    root.child_count = 3;
    let mut site = n("t_2", Some("t_1"), "搭站点 Build the site", "running");
    site.child_count = 2;
    site.badges = Badges {
        done: 1,
        total: 2,
        ..Badges::default()
    };
    let mut theme = n("t_4", Some("t_2"), "选主题", "done");
    theme.model = Some("sonnet".into());
    Data {
        nodes: vec![
            root,
            site,
            theme,
            n("t_5", Some("t_2"), "部署到 Pages", "todo"),
            n("t_3", Some("t_1"), "写第一篇文章", "done"),
            n("t_6", Some("t_1"), "配域名 DNS", "blocked"),
        ],
        deps: vec![
            Dep {
                blocker_id: "t_2".into(),
                blocked_id: "t_6".into(),
            },
            Dep {
                blocker_id: "t_4".into(),
                blocked_id: "t_5".into(),
            },
        ],
        loaded: true,
        connected: true,
        ..Data::default()
    }
}

#[test]
fn v_draws_boxes_lines_and_arrows_and_clicks_select_a_box() {
    let d = demo();
    let mut p = Page::new("t_1".into());
    let list = screen(80, 34, |f| p.draw(f, &d));
    assert!(!list.contains('╭'), "{list}");
    p.key(&key('v'), &d);
    let s = screen(80, 34, |f| p.draw(f, &d));
    println!("{s}");
    assert!(s.contains("树 · 图"), "{s}");
    assert!(s.contains("┏"), "selected box is heavy: {s}");
    assert!(s.contains("🔄 上线个人博客"), "{s}");
    assert!(s.contains("2/5"), "{s}");
    assert!(s.contains('◂'), "dependency arrow: {s}");
    assert!(s.contains('┬') || s.contains('├'), "{s}");
    let y = s.lines().position(|l| l.contains("写第一篇")).unwrap_or(0);
    let x = s
        .lines()
        .nth(y)
        .and_then(|l| l.find("写第一篇"))
        .map_or(0, |b| {
            unicode_width::UnicodeWidthStr::width(&s.lines().nth(y).unwrap_or("")[..b])
        });
    p.mouse(
        Mouse::Click,
        u16::try_from(x).unwrap_or(0),
        u16::try_from(y).unwrap_or(0),
        &d,
    );
    assert_eq!(p.sel(&d), "t_3");
    p.key(&code(KeyCode::Up), &d);
    assert_eq!(p.sel(&d), "t_2");
    p.key(&code(KeyCode::Right), &d);
    assert_eq!(p.sel(&d), "t_4");
    p.key(&code(KeyCode::Left), &d);
    p.key(&code(KeyCode::Left), &d);
    assert_eq!(p.sel(&d), "t_1");
    p.key(&key('v'), &d);
    assert!(!screen(80, 34, |f| p.draw(f, &d)).contains('╭'));
}

#[test]
fn a_narrow_page_scrolls_to_the_selected_box_and_never_splits_a_wide_glyph() {
    let d = demo();
    let mut p = Page::new("t_1".into());
    p.key(&key('v'), &d);
    p.key(&code(KeyCode::Right), &d);
    p.key(&code(KeyCode::Right), &d);
    p.key(&code(KeyCode::Down), &d);
    assert_eq!(p.sel(&d), "t_5");
    let s = screen(30, 30, |f| p.draw(f, &d));
    println!("{s}");
    assert!(s.contains("部署到"), "{s}");
    assert!(!s.contains("上线个人"), "scrolled away from the root: {s}");
    let tiny = screen(12, 20, |f| p.draw(f, &d));
    assert!(
        !tiny.contains('┏'),
        "too narrow for a box: list instead {tiny}"
    );
}
