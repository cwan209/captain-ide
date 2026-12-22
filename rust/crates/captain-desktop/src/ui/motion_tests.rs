// The one-off motions on GPUI's test clock: they start only when told, and end.
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui_kit::{Context, TestAppContext, WindowHandle};

use super::*;

/// What a page would keep: changed by the test, read while rendering.
#[derive(Default)]
struct Asked {
    key: Cell<u32>,
    open: Cell<bool>,
    to: Cell<f32>,
    /// What each redraw got: (once, glide, whether the fold's content was built).
    drawn: RefCell<Vec<(f32, f32, bool)>>,
}

struct Page(Rc<Asked>);

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let a = &self.0;
        let t = once("once", a.key.get(), Duration::from_millis(300), window, cx);
        let x = glide("glide", a.to.get(), window, cx);
        let mut built = false;
        let fold = fold("fold", a.open.get(), window, cx, |_, _| {
            built = true;
            div().h(px(80.)).into_any_element()
        });
        a.drawn.borrow_mut().push((t, x, built));
        fade_in("page", a.key.get(), div().child(fold))
    }
}

fn open(cx: &mut TestAppContext) -> (WindowHandle<Page>, Rc<Asked>) {
    cx.update(gpui_kit::init);
    let asked = Rc::new(Asked::default());
    let window = cx.add_window(|_, _| Page(Rc::clone(&asked)));
    (window, asked)
}

/// Half a second of a 60 Hz screen; what each redraw got.
fn run(
    window: WindowHandle<Page>,
    asked: &Asked,
    cx: &mut TestAppContext,
) -> Vec<(f32, f32, bool)> {
    window.update(cx, |_, _, cx| cx.notify()).unwrap();
    cx.run_until_parked();
    for _ in 0..60 {
        cx.executor().advance_clock(Duration::from_micros(16_667));
        cx.update_window(window.into(), |_, window, cx| {
            window.simulate_next_frame(cx)
        })
        .unwrap();
        cx.run_until_parked();
    }
    asked.drawn.take()
}

#[gpui_kit::test]
fn a_change_moves_once_and_then_all_is_still(cx: &mut TestAppContext) {
    let (window, asked) = open(cx);
    // Nothing moves on its own when a page opens, except the page fading in.
    let first = run(window, &asked, cx);
    assert!(first.iter().all(|d| *d == (1., 0., false)), "{first:?}");
    assert!(run(window, &asked, cx).len() <= 2);

    asked.key.set(1);
    asked.open.set(true);
    asked.to.set(100.);
    let moved = run(window, &asked, cx);
    assert!(moved[0].0 < 0.1, "{moved:?}");
    assert!(moved.iter().any(|d| d.0 > 0.2 && d.0 < 0.95), "{moved:?}");
    assert!(moved.iter().any(|d| d.1 > 5. && d.1 < 95.), "{moved:?}");
    assert_eq!(moved.last(), Some(&(1., 100., true)));
    assert!(run(window, &asked, cx).len() <= 2, "still moving");

    // Shut: the content goes only once it is out of sight.
    asked.open.set(false);
    let shut = run(window, &asked, cx);
    assert!(shut[0].2);
    assert_eq!(shut.last(), Some(&(1., 100., false)));
}

#[gpui_kit::test]
fn with_reduced_motion_everything_is_there_at_once(cx: &mut TestAppContext) {
    let (window, asked) = open(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    run(window, &asked, cx);
    asked.key.set(1);
    asked.open.set(true);
    asked.to.set(100.);
    let drawn = run(window, &asked, cx);
    assert!(drawn.iter().all(|d| *d == (1., 100., true)), "{drawn:?}");
    assert!(drawn.len() <= 3, "{} redraws", drawn.len());
}
