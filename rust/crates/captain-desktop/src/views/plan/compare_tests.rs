//! The options of a decision side by side, over the demo's plan.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::component::text::CaretAffinity;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Bounds, Pixels, TestAppContext, WindowHandle, base::Root, px};

use super::page_tests::calls;
use super::parts::Alternative;
use super::parts_view_tests::open_demo;

fn at(handle: WindowHandle<Root>, id: &str, cx: &mut TestAppContext) -> Bounds<Pixels> {
    let id = id.to_owned();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        window.find(gpui_kit::SharedString::from(id)).bounds()
    })
    .unwrap()
}

#[gpui_kit::test]
fn options_are_columns_and_go_below_each_other_when_narrow(cx: &mut TestAppContext) {
    let (wide, _, _) = open_demo(1200., 2400., cx);
    let [a, b, c] = [0, 1, 2].map(|k| at(wide, &format!("plan-side-0-{k}"), cx));
    assert!(
        a.top() == b.top() && b.top() == c.top(),
        "{a:?} {b:?} {c:?}"
    );
    assert!(a.right() <= b.left() && b.right() <= c.left());
    assert!((a.size.width - c.size.width).abs() <= px(1.), "one width");
    let ends = [0, 1, 2].map(|k| at(wide, &format!("plan-pick-0-{k}"), cx).bottom());
    assert!(ends.iter().all(|e| *e == ends[0]), "{ends:?}");

    // Two and one, then one at a time; never cut off.
    for (width, second_beside) in [(640., true), (440., false)] {
        let (narrow, _, _) = open_demo(width, 4000., cx);
        let [a, b, c] = [0, 1, 2].map(|k| at(narrow, &format!("plan-side-0-{k}"), cx));
        assert_eq!(a.top() == b.top(), second_beside, "{a:?} {b:?}");
        assert!(b.top() < c.top() && a.left() == c.left(), "{b:?} {c:?}");
        assert!(b.right() <= px(width) && c.right() <= px(width));
    }
}

#[gpui_kit::test]
fn the_code_opens_for_every_option_at_once(cx: &mut TestAppContext) {
    let (handle, _, _) = open_demo(1200., 3000., cx);
    let mut code = |click: bool| {
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            if click {
                window.click("plan-code-0", cx);
                window.render_frame(cx);
            }
            let texts = gpui_kit::base::test_support::texts(window);
            ["policy_for(method), ||", "retry(3, ||"]
                .map(|w| texts.iter().any(|t| t.text().contains(w)))
        })
        .unwrap()
    };
    assert_eq!(code(false), [false, false]);
    assert_eq!(code(true), [true, true]);
    assert_eq!(code(true), [false, false]);
}

#[gpui_kit::test]
fn every_option_can_be_commented_on(cx: &mut TestAppContext) {
    let (_, page, _) = open_demo(1200., 2400., cx);
    cx.update(|cx| {
        let p = page.read(cx);
        let doc = p.data.doc.as_ref().unwrap();
        for words in ["后台来重试", "关掉终端也会继续重试", "二十多个命令都要改"]
        {
            let from = doc.markdown.find(words).unwrap();
            let q = super::anchor::quote_at(&p.data, doc, from..from + words.len()).unwrap();
            assert_eq!(q.quote, words);
            let row = p.doc.row_at(from).map(|r| p.doc.rows[r].clone());
            assert_eq!(row, Some(super::document::Row::Decision(0)));
        }
    });
}

/// A comment on an option that is not picked: marked in its column, its card under the decision.
#[gpui_kit::test]
fn a_comment_shows_in_the_column_of_its_option(cx: &mut TestAppContext) {
    let (handle, page, _) = open_demo(1200., 2400., cx);
    let words = "关掉终端也会继续重试";
    let from = cx.update(|cx| {
        page.update(cx, |p, cx| {
            let mut d = p.data.clone();
            let doc = d.doc.as_ref().unwrap();
            let before = |s: &str| s[..s.find(words).unwrap()].encode_utf16().count();
            let start = before(doc.prose());
            let from = doc.markdown.find(words).unwrap();
            d.threads[0].quote = words.into();
            d.threads[0].anchor = Some(super::data::Anchor {
                start,
                end: start + words.encode_utf16().count(),
            });
            p.show(d, cx);
            from
        })
    });
    cx.run_until_parked();
    let option = at(handle, "plan-side-0-2", cx);
    let card = at(handle, "plan-card-ct_00000000000000000000000000000001", cx);
    let decision = at(handle, "plan-decision-0", cx);
    let next = at(handle, "plan-decision-1", cx);
    assert!(card.top() >= decision.bottom() && card.bottom() <= next.top());
    let said = cx.update(|cx| {
        let doc = page.read(cx).text();
        doc.bounds_at(from, CaretAffinity::Downstream, cx).unwrap()
    });
    assert!(said.left() >= option.left() && said.right() <= option.right());
    assert!(said.top() > option.bottom() && said.bottom() < decision.bottom());
}

#[test]
fn an_option_reads_its_answers_beside_its_name() {
    let a: Alternative =
        serde_json::from_str(r#"{"choice": "Rust", "pros": "Stays", "new": 1}"#).unwrap();
    assert_eq!(
        (a.choice.as_str(), a.details.pros.as_deref()),
        ("Rust", Some("Stays"))
    );
}

#[gpui_kit::test]
fn an_option_is_picked_in_its_column_and_goes_to_the_writer(cx: &mut TestAppContext) {
    let (handle, page, store) = open_demo(1200., 2400., cx);
    let shows = |cx: &mut TestAppContext, words: &str| {
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            gpui_kit::base::test_support::texts(window)
                .iter()
                .any(|x| x.text().contains(words))
        })
        .unwrap()
    };
    let told = |cx: &mut TestAppContext| {
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            window.try_find("plan-picked-1").is_some()
        })
        .unwrap()
    };
    // Both, with nothing pressed.
    assert!(shows(cx, "SAFE.contains") && shows(cx, "rsplit"));
    let click = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    click(cx, "plan-pick-1-1");
    assert!(told(cx));
    // Back and forth sends nothing.
    click(cx, "plan-pick-1-0");
    assert!(!told(cx));
    click(cx, "plan-pick-1-1");
    assert!(calls(cx, &store, "ask.answer").is_empty());
    // ⌘↵ is the main button's key: it must not approve over a pick.
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("plan-approve").is_none());
        let focus = page.read(cx).focus_handle();
        window.focus(&focus, cx);
        window.render_frame(cx);
        let mac = cfg!(target_os = "macos");
        window.press(if mac { "cmd-enter" } else { "ctrl-enter" }, cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(calls(cx, &store, "plan.approve").is_empty());
    let sent = calls(cx, &store, "ask.answer");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        sent[0].params["text"],
        "这几个决定换一下：\n- 把「能重试的调用写成一张表」换成「按名字猜（get、list 开头的都重试）」"
    );
}
