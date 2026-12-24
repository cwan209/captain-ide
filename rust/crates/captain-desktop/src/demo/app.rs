//! The demo window's frame: a tab per component, Home in the top-left.
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Task, Window, WindowBounds,
    WindowOptions,
    assets::Assets,
    component::{
        ActiveTheme as _, Theme, ThemeMode,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    div, px, size,
};

use super::{diff::DiffPanel, plan};
use crate::app::nav;
use crate::views::plan::PlanPage;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Plan,
    Diff,
}

impl Page {
    const ALL: [Self; 2] = [Self::Plan, Self::Diff];

    fn id(self) -> &'static str {
        match self {
            Self::Plan => "tab-plan",
            Self::Diff => "tab-diff",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Plan => "计划评审",
            Self::Diff => "代码 diff",
        }
    }
}

#[derive(Debug)]
pub struct DemoApp {
    page: Page,
    pub plan: Entity<PlanPage>,
    pub diff: Entity<DiffPanel>,
}

impl DemoApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // The plan page reads the app's store: a fake one with a fixed plan, unless a test or the
        // app already installed one.
        if !cx.has_global::<nav::Shell>() {
            nav::install(
                |_| {
                    if shop() {
                        super::shop::store()
                    } else {
                        plan::store()
                    }
                },
                cx,
            );
        }
        // `CAPTAIN_DEMO_DARK=1` shows the dark colours.
        if std::env::var_os("CAPTAIN_DEMO_DARK").is_some() {
            Theme::change(ThemeMode::Dark, Some(window), cx);
        }
        Self {
            page: Page::Plan,
            plan: cx.new(|cx| PlanPage::new(plan::ROOT, window, cx)),
            diff: cx.new(DiffPanel::new),
        }
    }

    #[must_use]
    pub fn page(&self) -> Page {
        self.page
    }

    pub fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        cx.notify();
    }
}

impl Render for DemoApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let body = match self.page {
            Page::Plan => self.plan.clone().into_any_element(),
            Page::Diff => self.diff.clone().into_any_element(),
        };
        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        Button::new("home")
                            .ghost()
                            .label("🏠 主页")
                            .on_click(cx.listener(|this, _, _, cx| this.show(Page::Plan, cx))),
                    )
                    .child(div().w(px(1.)).h(px(18.)).bg(theme.border))
                    .children(Page::ALL.map(|page| {
                        let b = Button::new(page.id())
                            .label(SharedString::from(page.label()))
                            .on_click(cx.listener(move |this, _, _, cx| this.show(page, cx)));
                        if page == self.page {
                            b.primary()
                        } else {
                            b.ghost()
                        }
                    })),
            )
            .child(div().flex_1().min_h_0().child(body))
    }
}

/// Opens the demo window through `gpui_kit::open_window`, which wraps it in a `Root` and is what
/// the driver attaches to.
pub fn open(cx: &mut App) -> Task<gpui_kit::Result<(AnyWindowHandle, Entity<DemoApp>)>> {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1100.), px(720.)),
            cx,
        ))),
        titlebar: Some(gpui_kit::TitlebarOptions {
            title: Some("Captain — G0-b 组件演示".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| DemoApp::new(window, cx))
    })
}

pub fn run() {
    gpui_kit::application().with_assets(Assets).run(|cx| {
        gpui_kit::init(cx);
        crate::ui::launch::install(cx);
        open(cx).detach();
    });
}

/// `CAPTAIN_DEMO_PLAN=shop` shows the plan of three layers.
fn shop() -> bool {
    std::env::var("CAPTAIN_DEMO_PLAN").is_ok_and(|p| p == "shop")
}
