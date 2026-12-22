//! Shell code blocks in Captain's messages get a ▶ that runs them, as in Claude Code (Luke 12/21:
//! "有一个命令，我可以点一个 play，它就可以在里面跑"). The command runs in a terminal pane under the
//! conversation, in Captain's workspace, with the person's own shell: the click is their decision,
//! so there is no confirm. The pane shows it running, then how it ended and its exit code.

use std::sync::Arc;

use gpui_kit::base::MarkdownExtensions;
use gpui_kit::base::text::{MarkdownNode, markdown_ast::Node};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Entity, SharedString, Subscription, TestSupportExt as _,
    Window, div,
};

use crate::term::pane::{Connect, TermPane};
use crate::term::source::Source;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// The custom block's name in gpui-kit's Markdown tree.
const NAME: &str = "captain-run-block";

/// Fence languages that are commands for a shell. Others keep gpui-kit's own code block.
const SHELLS: &[&str] = &["sh", "bash", "zsh", "shell", "console"];

/// What the ▶ of one block does: the owner runs the command (see [`Run::start`]).
pub type OnRun = Arc<dyn Fn(String, &mut Window, &mut App) + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Block {
    lang: String,
    code: String,
}

/// The command a fenced block runs. A `console` block is a transcript: when its lines carry a
/// `$ ` prompt, only those lines are commands (the rest is their output), without the prompt.
#[must_use]
pub fn command(lang: &str, code: &str) -> Option<String> {
    let lang = lang.trim().to_ascii_lowercase();
    if !SHELLS.contains(&lang.as_str()) {
        return None;
    }
    let prompted: Vec<&str> = code.lines().filter_map(|l| l.strip_prefix("$ ")).collect();
    let cmd = if lang == "console" && !prompted.is_empty() {
        prompted.join("\n")
    } else {
        code.to_owned()
    };
    let cmd = cmd.trim().to_owned();
    (!cmd.is_empty()).then_some(cmd)
}

/// `ext` with shell blocks drawn with ▶ and a copy button.
#[must_use]
pub fn extend(ext: MarkdownExtensions, on_run: OnRun) -> MarkdownExtensions {
    ext.block_parser(|node, _| {
        let Node::Code(code) = node else { return None };
        let lang = code.lang.clone().unwrap_or_default();
        command(&lang, &code.value)?;
        let block = Block {
            lang,
            code: code.value.clone(),
        };
        let text = block.code.clone();
        Some(MarkdownNode::new(NAME, block).text(text))
    })
    .block_renderer(NAME, move |node, _, cx| match node.data::<Block>() {
        Some(b) => render(b, block_key(node), &on_run, cx),
        None => div().into_any_element(),
    })
}

/// Where the block starts in its message: ids must differ between blocks of one message, or a
/// click on the second lands on the first (Mac mini check of #714).
fn block_key(node: &MarkdownNode) -> usize {
    node.source_range().map_or(0, |r| r.start)
}

fn render(b: &Block, key: usize, on_run: &OnRun, cx: &App) -> AnyElement {
    let cmd = command(&b.lang, &b.code).unwrap_or_default();
    let copy = b.code.clone();
    let on_run = Arc::clone(on_run);
    v_flex()
        .id(SharedString::from(format!("run-block-{key}")))
        .test_support()
        .aria_label(SharedString::from(b.code.clone()))
        .my_1()
        .rounded_md()
        .border_1()
        .border_color(Tone::Border.hsla(cx))
        .bg(Tone::Background.hsla(cx))
        .child(
            h_flex()
                .px_2()
                .py_1()
                .gap_1()
                .border_b_1()
                .border_color(Tone::Border.hsla(cx))
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .text_color(Tone::Muted.hsla(cx))
                        .child(b.lang.clone()),
                )
                .child(
                    parts::secondary(
                        SharedString::from(format!("run-block-{key}-copy")),
                        t!("复制", "Copy"),
                        cx,
                    )
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                    }),
                )
                .child(
                    parts::secondary(
                        SharedString::from(format!("run-block-{key}-run")),
                        t!("▶ 运行", "▶ Run"),
                        cx,
                    )
                    .on_click(move |_, window, cx| on_run(cmd.clone(), window, cx)),
                ),
        )
        .child(
            div()
                .px_2()
                .py_1()
                .text_sm()
                .font_family(crate::ui::mono(cx))
                .child(b.code.trim_end().to_owned()),
        )
        .into_any_element()
}

/// Runs `cmd` with the person's login shell (their PATH, as in their own terminal) in `dir`,
/// echoing it first so the pane says what ran.
#[must_use]
pub fn argv(cmd: &str, dir: &str, shell: &str) -> Vec<String> {
    vec![
        "/bin/sh".into(),
        "-c".into(),
        "cd \"$1\" 2>/dev/null || cd; printf '$ %s\\n' \"$3\"; exec \"$2\" -lic \"$3\"".into(),
        "sh".into(),
        dir.to_owned(),
        shell.to_owned(),
        cmd.to_owned(),
    ]
}

/// One command started from a block, and its pane.
#[allow(missing_debug_implementations)] // holds entities
pub struct Run {
    pub cmd: String,
    pub pane: Entity<TermPane>,
    _sub: Subscription,
}

impl Run {
    /// Starts `cmd` in `dir` with the keyboard in its pane: it may ask for something, even a
    /// password, and typing that into the chat box sent it to Captain (C21, 12/22). Once it has
    /// ended, `back` takes the keyboard home, unless the person typed in the pane: what they are
    /// still typing must not land in the chat halfway.
    ///
    /// `cx` re-renders its owner when the command ends. Without `real` (a fake store: headless
    /// tests, whose scheduler refuses a pty's threads) nothing runs.
    pub fn start<V: 'static>(
        cmd: String,
        dir: &str,
        real: bool,
        back: fn(&V, &mut Window, &mut Context<V>),
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_owned());
        let argv = argv(&cmd, dir, &shell);
        let connect: Connect = if real {
            Box::new(move |cols, rows| Source::local(&argv, cols, rows))
        } else {
            Box::new(|_, _| Ok(Source::fed()))
        };
        let pane =
            cx.new(|cx| TermPane::new(t!("命令", "Command").into(), connect, cx).in_dir(dir));
        let focus = pane.read(cx).focus_handle().clone();
        window.focus(&focus, cx);
        // Output notifies the pane only; its owner redraws when the command starts or ends.
        let mut seen: Option<Option<String>> = None;
        let sub = cx.observe_in(&pane, window, move |owner, pane, window, cx| {
            let (now, typed) = {
                let sh = pane.read(cx).shared.borrow();
                (sh.status.clone(), sh.typed)
            };
            if seen.as_ref() != Some(&now) {
                if now.is_some() && !typed && focus.is_focused(window) {
                    back(owner, window, cx);
                }
                seen = Some(now);
                cx.notify();
            }
        });
        Self {
            cmd,
            pane,
            _sub: sub,
        }
    }

    fn state(&self, cx: &App) -> String {
        self.pane
            .read(cx)
            .shared
            .borrow()
            .status
            .clone()
            .unwrap_or_else(|| t!("运行中…", "Running…").to_owned())
    }

    /// The pane with a header: the command, running or how it ended, and a close button
    /// (closing a running command stops it).
    pub fn render(
        &self,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
        cx: &App,
    ) -> AnyElement {
        let state = self.state(cx);
        let first = self.cmd.lines().next().unwrap_or_default().to_owned();
        v_flex()
            .id("captain-run")
            .test_support()
            .aria_label(SharedString::from(tf!(
                "{first} · {state}",
                "{first} · {state}"
            )))
            .flex_none()
            .h(gpui_kit::px(220.))
            .border_t_1()
            .border_color(Tone::Border.hsla(cx))
            .child(
                h_flex()
                    .px_3()
                    .py_1()
                    .gap_2()
                    .text_sm()
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .font_family(crate::ui::mono(cx))
                            .child(first),
                    )
                    .child(div().text_color(Tone::Muted.hsla(cx)).child(state))
                    .child(
                        parts::quiet("captain-run-close", t!("关闭", "Close"))
                            .on_click(move |_, window, cx| on_close(window, cx)),
                    ),
            )
            .child(div().flex_1().min_h_0().child(self.pane.clone()))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_shell_blocks_run_and_console_runs_its_prompted_lines() {
        assert_eq!(command("bash", "ls -la\n").as_deref(), Some("ls -la"));
        assert_eq!(command("ZSH", "a\nb").as_deref(), Some("a\nb"));
        assert_eq!(command("rust", "fn main() {}"), None);
        assert_eq!(command("", "ls"), None);
        assert_eq!(command("sh", "  \n"), None);
        assert_eq!(
            command("console", "$ cargo test\nok\n$ git status\nclean").as_deref(),
            Some("cargo test\ngit status")
        );
        assert_eq!(command("console", "make").as_deref(), Some("make"));
    }

    #[test]
    fn the_command_runs_in_the_workspace_with_the_login_shell() {
        let a = argv("echo 'hi there'", "/w s", "/bin/zsh");
        assert_eq!(a[4], "/w s");
        assert_eq!(a[5], "/bin/zsh");
        assert_eq!(a[6], "echo 'hi there'");
        // The script itself never contains the command: no quoting to get wrong.
        assert!(!a[2].contains("echo"));
    }
}
