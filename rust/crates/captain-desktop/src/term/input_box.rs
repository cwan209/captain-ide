//! The optional input box under a terminal (DESKTOP-PLAN §4: "终端下有输入框"): a gpui-kit text
//! area where Chinese input methods always work. ⏎ sends the whole message, ⇧⏎ starts a new line
//! (#590) and the box grows with it up to a few rows. What
//! sending means is the owner's: `run.send` for an agent (the message lands as one paste, the way
//! Captain's messages do), or typing into the pane for a local program.

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Focusable as _, SharedString, Subscription, Window, div};

/// The box starts one row tall and grows with ⇧⏎ lines up to this many before it scrolls.
const MIN_ROWS: usize = 1;
const MAX_ROWS: usize = 6;

/// Called with the trimmed message; the box is already cleared. An owner whose send fails gives it
/// back with [`TermInput::put_back`].
pub type OnSend = Box<dyn Fn(String, &mut Window, &mut App)>;

pub struct TermInput {
    pub input: Entity<TextareaState>,
    /// A line under the box ("发送中…", an error), set by the owner.
    pub note: Option<SharedString>,
    _sub: Subscription,
    /// Alive while the words are kept.
    #[allow(dead_code)]
    kept: Option<Subscription>,
}

impl std::fmt::Debug for TermInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TermInput")
            .field("note", &self.note)
            .finish_non_exhaustive()
    }
}

impl TermInput {
    pub fn new(
        placeholder: impl Into<SharedString>,
        on_send: OnSend,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = placeholder.into();
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(placeholder)
                .submit_on_enter(true)
                .auto_grow(MIN_ROWS, MAX_ROWS)
        });
        let sub = cx.subscribe_in(
            &input,
            window,
            move |_, input, ev: &InputEvent, window, cx| {
                // Plain ⏎ sends; ⇧⏎ has already put its newline in the text.
                if let InputEvent::PressEnter { shift: false, .. } = ev
                    && let Some(text) = take(input, window, cx)
                {
                    on_send(text, window, cx);
                }
            },
        );
        Self {
            input,
            note: None,
            _sub: sub,
            kept: None,
        }
    }
}

impl TermInput {
    /// Keeps what is written here under `key` for the next box with that key (`ui::kept`).
    pub fn keep(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        self.kept = Some(crate::ui::kept::keep(key, &self.input, window, cx));
    }

    /// The person is writing here.
    #[must_use]
    pub fn has_keys(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
    }

    /// The trimmed message, clearing the box: for an owner's own send button. `None` when empty.
    pub fn take(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<String> {
        take(&self.input, window, cx)
    }

    /// A message that was not sent, in front of what was typed since.
    pub fn put_back(&self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| {
            let typed = s.value();
            let all = if typed.trim().is_empty() {
                text.to_owned()
            } else {
                format!("{text}\n{typed}")
            };
            let end = all.len();
            s.set_value(all, window, cx);
            // Setting it puts the cursor in front.
            s.set_selections(vec![(end..end, false)], cx);
        });
    }
}

fn take(input: &Entity<TextareaState>, window: &mut Window, cx: &mut App) -> Option<String> {
    let text = input.read(cx).value().trim().to_owned();
    if text.is_empty() {
        return None;
    }
    input.update(cx, |s, cx| s.set_value("", window, cx));
    Some(text)
}

impl Render for TermInput {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("term-input")
            .test_support()
            .flex()
            .flex_col()
            .gap_1()
            .child(Textarea::new(&self.input).w_full())
            .children(self.note.clone().map(|n| {
                div()
                    .id("term-input-note")
                    .test_support()
                    .text_xs()
                    .child(n)
            }))
    }
}
