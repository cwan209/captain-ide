//! How a check looks: which one, how far it is, and each thing the verifier said or ran.

use std::borrow::Cow;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, TestSupportExt as _, Window, div, px};

use super::commands::lasted;
use super::entries::{Entry, numbers, progress};
use super::log::{Item, Step, trouble};
use super::view::CheckView;
use crate::ui::marks;
use crate::ui::parts;
use crate::ui::scroll;
use crate::ui::status_ring::{Ring, StatusRing};
use crate::ui::tone::Tone;
use crate::views::score;
use crate::{t, tf};

/// Lines of an output that show without a click: its last ones.
const FOLDED: usize = 3;
/// Characters of a line that shows in one row: more than the widest window has room for.
const ROW: usize = 400;
/// Characters a line may have on average where lines wrap.
const WIDE: usize = 160;

pub(super) fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// The last `n` lines of `s`, or less of lines that are very long.
pub(super) fn end_of(s: &str, n: usize) -> Cow<'_, str> {
    let from = s
        .rmatch_indices('\n')
        .nth(n - 1)
        .map_or(0, |(at, _)| at + 1);
    let end = &s[from..];
    match end.char_indices().rev().nth(n * WIDE - 1) {
        Some((at, _)) if at > 0 => format!("…{}", &end[at..]).into(),
        _ => end.into(),
    }
}

/// The last lines that say something, each in one row: `capi whoami --json` prints one long line,
/// and it filled the page (Mac mini 12/24).
fn last_lines(s: &str, n: usize) -> Vec<String> {
    let said = s.lines().rev().filter(|l| !l.trim().is_empty()).take(n);
    let mut rows: Vec<String> = said.map(|l| l.chars().take(ROW).collect()).collect();
    rows.reverse();
    rows
}

pub(super) fn last_rows(s: &str, n: usize, cx: &Context<CheckView>) -> AnyElement {
    let row = |l: String| div().truncate().child(l);
    v_flex()
        .text_xs()
        .font_family(crate::ui::mono(cx))
        .text_color(Tone::Muted.hsla(cx))
        .children(last_lines(s, n).into_iter().map(row))
        .into_any_element()
}

/// What a step does, in the verifier's words or ours.
fn heading(s: &Step) -> String {
    if s.is_verdict() {
        return t!("写下结论", "Records the verdict").to_owned();
    }
    let what = &s.what;
    s.reason().map_or_else(
        || match s.tool.as_str() {
            "Bash" => t!("运行命令", "Runs a command").to_owned(),
            "Read" => tf!("读 {what}", "Reads {what}"),
            "Grep" | "Glob" => tf!("找 {what}", "Looks for {what}"),
            tool => format!("{tool} {what}"),
        },
        str::to_owned,
    )
}

fn hands_in(i: &Item) -> bool {
    matches!(i, Item::Step(s) if s.is_verdict() && s.ok == Some(true))
}

impl CheckView {
    /// One button for each check, when there is more than one.
    fn picks(all: &[Entry], chosen: &Entry, cx: &Context<Self>) -> Option<AnyElement> {
        let now = now();
        let row = h_flex().id("check-picks").flex_wrap().gap_1();
        let button = |(i, e): (usize, &Entry)| {
            let label = match e.ago(now) {
                Some(ago) => format!("{} · {ago}", e.label),
                None => e.label.clone(),
            };
            let key = e.key.clone();
            parts::choice(("check-pick", i), label, e.key == chosen.key, cx)
                .small()
                .on_click(cx.listener(move |this, _, _, cx| this.pick(key.clone(), cx)))
        };
        (all.len() > 1).then(|| {
            row.children(all.iter().enumerate().map(button))
                .into_any_element()
        })
    }

    /// `haiku · 验收中`, and the criterion it is at.
    fn head(&self, e: &Entry, one: bool, cx: &Context<Self>) -> AnyElement {
        let data = self.store.read(cx).data();
        let seen = e.run.as_ref().and_then(|r| self.logs.get(r));
        // It goes on for some seconds after its verdict, but not at a criterion.
        let going = e.live && !self.judged(e);
        let at = seen.filter(|_| going).map(|s| s.log.at());
        let acceptance = data.node(&self.task).map(|n| n.acceptance.as_str());
        let line = progress(&at.unwrap_or_default(), acceptance.unwrap_or_default());
        v_flex()
            .gap_0p5()
            .child(
                h_flex()
                    .id("check-head")
                    .test_support()
                    .aria_label(SharedString::from(e.label.clone()))
                    .gap_2()
                    .when(going, |d| {
                        d.child(StatusRing::new("check-ring", Ring::Running))
                    })
                    // Several have their buttons above, which say it.
                    .when(one, |d| d.child(div().text_sm().child(e.label.clone())))
                    .when(going, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(Tone::Muted.hsla(cx))
                                .child(t!("只能看，不能打字", "Read-only")),
                        )
                    }),
            )
            .children(line.map(|l| {
                div()
                    .id("check-progress")
                    .test_support()
                    .aria_label(SharedString::from(l.clone()))
                    .text_sm()
                    .text_color(Tone::Running.hsla(cx))
                    .child(l)
            }))
            .into_any_element()
    }

    /// What ran before the verifier: the repository's own checks.
    fn commands(e: &Entry, cx: &Context<Self>) -> Option<AnyElement> {
        let v = e.commands.as_ref()?;
        let failed = v.result != "pass";
        let said = v.summary.trim();
        // "verify commands passed: make, make test" is the daemon's own line.
        let said = said
            .strip_prefix("verify commands passed: ")
            .or_else(|| Some(said.strip_prefix(score::TESTS_PASSED)?.trim_matches('`')))
            .unwrap_or(said);
        let head = format!("{} · {}", v.commands_name(), v.words());
        Some(
            parts::card(cx)
                .id("check-commands")
                .test_support()
                .gap_1()
                .child(div().text_sm().child(head))
                .child(output(said, cx))
                .when(!failed, |d| d.text_color(Tone::Muted.hsla(cx)))
                .into_any_element(),
        )
    }

    fn step(&self, run: &str, i: usize, s: &Step, live: bool, cx: &Context<Self>) -> AnyElement {
        let key = (run.to_owned(), i);
        let open = self.open.contains(&key);
        let muted = Tone::Muted.hsla(cx);
        let mark: AnyElement = match s.ok {
            None if live => {
                StatusRing::new(("check-step-ring", i), Ring::Running).into_any_element()
            }
            // No tick or cross: those would read as the criterion's result.
            _ => div().text_color(muted).child("•").into_any_element(),
        };
        let took = s.start.zip(s.end).map(|(a, b)| b - a).filter(|n| *n > 0);
        let took = took.map(lasted);
        let ended: Vec<String> = trouble(s).into_iter().chain(took).collect();
        let ended = ended.join(" · ");
        // The verdict's holds all of its text, which its card shows.
        let shows_command = s.tool == "Bash" && (open || !s.is_verdict());
        let command = if open {
            s.what.as_str()
        } else {
            s.what.lines().next().unwrap_or_default()
        };
        let out = if open {
            output(&s.out, cx)
        } else {
            last_rows(&s.out, FOLDED, cx)
        };
        let at = s.criteria();
        let number = (!at.is_empty()).then(|| {
            let n = numbers(&at);
            if at.len() == 1 {
                tf!("第 {n} 条", "criterion {n}")
            } else {
                tf!("第 {n} 条", "criteria {n}")
            }
        });
        v_flex()
            .id(("check-step", i))
            .test_support()
            .aria_label(SharedString::from(heading(s)))
            .gap_1()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|d| d.bg(Tone::Selected.hsla(cx)))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(key.clone(), cx)))
            .child(
                h_flex()
                    .gap_2()
                    .child(h_flex().flex_none().w_4().justify_center().child(mark))
                    .child(div().min_w_0().text_sm().child(heading(s)))
                    .children(
                        number.map(|n| div().flex_none().text_xs().text_color(muted).child(n)),
                    )
                    .child(div().flex_1())
                    .children(
                        (!ended.is_empty())
                            .then(|| div().flex_none().text_xs().text_color(muted).child(ended)),
                    ),
            )
            .when(shows_command, |d| {
                d.child(
                    div()
                        .pl_6()
                        .text_xs()
                        .font_family(crate::ui::mono(cx))
                        .when(!open, gpui_kit::Styled::truncate)
                        .child(command.to_owned()),
                )
            })
            .when(!s.out.is_empty() && !s.is_verdict(), |d| {
                d.child(div().pl_6().child(out))
            })
            .when(open && s.cut, |d| {
                let cut = t!(
                    "更早的输出太长，没有显示",
                    "Its earlier output is too long to show"
                );
                d.child(div().pl_6().text_xs().text_color(muted).child(cut))
            })
            .into_any_element()
    }

    /// Whether its verdict is in: the news of it can come after the log's.
    fn judged(&self, e: &Entry) -> bool {
        let seen = e.run.as_ref().and_then(|r| self.logs.get(r));
        e.verdict.is_some() || seen.is_some_and(|s| s.log.items.iter().any(hands_in))
    }

    fn items(&self, e: &Entry, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(run) = &e.run else {
            return Vec::new();
        };
        let line = |text: String| {
            div()
                .id("check-line")
                .test_support()
                .aria_label(SharedString::from(text.clone()))
                .px_2()
                .text_sm()
                .text_color(Tone::Muted.hsla(cx))
                .child(text)
                .into_any_element()
        };
        let seen = self.logs.get(run);
        // Its turn is cut short once it handed in the verdict, and Claude calls that an error.
        let judged = self.judged(e);
        // What it says after that is the verdict once more, often broken off.
        let end = seen.and_then(|s| s.log.items.iter().position(hands_in));
        let mut out: Vec<AnyElement> = seen
            .into_iter()
            .flat_map(|s| s.log.items.iter().enumerate())
            .filter(|(i, item)| match item {
                Item::Failed(_) => !judged,
                Item::Note(_) => end.is_none_or(|end| *i < end),
                Item::Step(_) => true,
            })
            .map(|(i, item)| match item {
                Item::Note(said) => div()
                    .px_2()
                    .py_1()
                    .text_sm()
                    .child(marks::prose(said, cx))
                    .into_any_element(),
                Item::Step(s) => self.step(run, i, s, e.live, cx),
                Item::Failed(why) => {
                    line(tf!("它出错停下了：{why}", "It stopped on an error: {why}"))
                }
            })
            .collect();
        let empty = out.is_empty();
        match seen {
            Some(s) if s.failed => out.push(line(
                t!("读不到它的记录", "Its log could not be read").into(),
            )),
            Some(s) if s.whole && empty => out.push(line(
                t!("这次验收没有留下记录", "This check left no log").into(),
            )),
            _ if empty && e.live => out.push(line(
                t!(
                    "它刚开始，还没说什么",
                    "It has just started and said nothing yet"
                )
                .into(),
            )),
            _ if empty => out.push(line(t!("正在读…", "Reading…").into())),
            _ => {}
        }
        out
    }
}

pub(super) fn output(text: &str, cx: &Context<CheckView>) -> AnyElement {
    div()
        .text_xs()
        .font_family(crate::ui::mono(cx))
        .text_color(Tone::Muted.hsla(cx))
        .child(text.to_owned())
        .into_any_element()
}

impl Render for CheckView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.stick();
        let all = self.entries(cx);
        let page = div()
            .id("check-view")
            .test_support()
            .track_focus(&self.focus)
            .size_full();
        let Some(e) = self.chosen(&all) else {
            return page.child(parts::empty(
                t!("现在没有在验收", "Nothing is being checked now"),
                t!(
                    "仓库配置了检查命令时先跑它们，然后验收 agent 才开始",
                    "The repository's check commands run first, if it has any; then the verifier starts"
                ),
                cx,
            ));
        };
        let verdict = e.verdict.as_ref().map(|v| {
            parts::card(cx)
                .id("check-verdict")
                .test_support()
                .gap_1()
                .child(div().text_sm().child(v.words()))
                .child(
                    div()
                        .text_sm()
                        .child(marks::prose(&score::summary(&v.summary), cx)),
                )
        });
        let alone = e.commands.as_ref().filter(|_| e.run.is_none());
        let not_begun = alone.map(|v| {
            let why = if v.finished_by_commands() {
                t!(
                    "这一步靠它算完成，没有另派验收 agent。整个任务做完后会一起验收。",
                    "This finished the subtask, without a verifier. The whole task is verified at the end."
                )
            } else {
                t!(
                    "验收 agent 没有开始：检查命令全部通过，它才开始。",
                    "The verifier did not start: it starts once every check command has passed."
                )
            };
            div()
                .id("check-not-begun")
                .test_support()
                .px_2()
                .py_1()
                .text_sm()
                .child(why)
        });
        let body = v_flex()
            .id("check-body")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px_3()
            .py_2()
            .gap_1()
            .children(self.command_rows(e, cx).or_else(|| Self::commands(e, cx)))
            .children(not_begun)
            .children(self.items(e, cx))
            .children(verdict)
            // Off the lower edge.
            .child(
                div()
                    .id("check-body-end")
                    .test_support()
                    .flex_none()
                    .h(px(12.)),
            );
        page.child(
            v_flex()
                .size_full()
                .child(
                    v_flex()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(Tone::Border.hsla(cx))
                        .children(Self::picks(&all, e, cx))
                        .child(self.head(e, all.len() == 1, cx)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(scroll::with_bar(body, &self.scroll)),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folded_output_is_its_last_lines_and_never_a_page() {
        assert_eq!(end_of("a\nb\nc", 2), "b\nc");
        assert_eq!(end_of("a", 2), "a");
        let one_line = "长".repeat(2000);
        assert_eq!(end_of(&one_line, 3).chars().count(), 3 * WIDE + 1);
        assert!(end_of(&one_line, 3).starts_with('…'));
        assert_eq!(end_of(&"x".repeat(3 * WIDE), 3).len(), 3 * WIDE);
        assert_eq!(last_lines("a\n\nb\nc\n", 2), ["b", "c"]);
        assert_eq!(last_lines(&one_line, 3).concat().chars().count(), ROW);
    }
}
