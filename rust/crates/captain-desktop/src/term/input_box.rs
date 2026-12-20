//! The optional input box under a terminal (DESKTOP-PLAN §4: "终端下有输入框"): a one-line
//! gpui-kit input where Chinese input methods always work, sending the whole message on ⏎. What
//! sending means is the owner's: `run.send` for an agent (the message lands as one paste, the way
//! Captain's messages do), or typing into the pane for a local program.

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, SharedString, Subscription, Window, div};

/// Called with the trimmed message; the box is already cleared.
pub type OnSend = Box<dyn Fn(String, &mut Window, &mut App)>;

pub struct TermInput {
    pub input: Entity<InputState>,
    /// A line under the box ("发送中…", an error), set by the owner.
    pub note: Option<SharedString>,
    _sub: Subscription,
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
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub = cx.subscribe_in(
            &input,
            window,
            move |_, input, ev: &InputEvent, window, cx| {
                // ⇧⏎ stays a newline-free no-op: a one-line box sends on plain ⏎ only.
                if let InputEvent::PressEnter { shift: false, .. } = ev {
                    let text = input.read(cx).value().trim().to_owned();
                    if text.is_empty() {
                        return;
                    }
                    input.update(cx, |s, cx| s.set_value("", window, cx));
                    on_send(text, window, cx);
                }
            },
        );
        Self {
            input,
            note: None,
            _sub: sub,
        }
    }
}

impl Render for TermInput {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("term-input")
            .test_support()
            .flex()
            .flex_col()
            .gap_1()
            .child(Input::new(&self.input))
            .children(self.note.clone().map(|n| {
                div()
                    .id("term-input-note")
                    .test_support()
                    .text_xs()
                    .child(n)
            }))
    }
}
