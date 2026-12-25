//! What the 结果 tab says, from `task.result`, `verdict.list` and the store. Platform-free.
//!
//! Results are external data: parsed leniently with serde, unknown fields ignored.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::store::model::{Data, Node, ago, unix_seconds};
use crate::ui::tone::Tone;
use crate::views::asks::verdict::{Check, Mark, check_line, read};
use crate::views::sidebar::rollup::Rollup;
use crate::views::standing::word;
use crate::views::status::Status;
use crate::views::task::detail::{Evidence, detail};
use crate::views::task::menu::calls::Call;
use crate::views::task::shipped::Item;
use crate::{t, tf};

/// The words an agent ended its work with.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Reply {
    pub task_id: String,
    pub role: String,
    pub model: String,
    pub text: String,
    /// Only the start of it is here.
    pub text_cut: bool,
    pub at: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Replies {
    pub reply: Option<Reply>,
    pub subtasks: Vec<Reply>,
}

#[must_use]
pub fn result_call(task: &str) -> Call {
    Call::new("task.result", json!({ "id": task }), "")
}

#[must_use]
pub fn replies(result: &Value) -> Replies {
    serde_json::from_value(result.clone()).unwrap_or_default()
}

/// The first line: does it hold, and who says so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Headline {
    pub text: String,
    pub tone: Tone,
    /// `验收者 opus 判定`.
    pub by: Option<String>,
}

#[must_use]
pub fn headline(d: &Data, n: &Node) -> Headline {
    let x = detail(d, n);
    let cancelled = n.display_state == "cancelled";
    let by = x.judged_by.map(|who| tf!("{who} 判定", "judged by {who}"));
    match x.evidence {
        Some((Evidence::Checking, text)) => Headline {
            text,
            tone: Tone::Muted,
            by: None,
        },
        Some((kind, verdict)) => {
            let done = n.display_state == "done";
            let text = match kind {
                _ if cancelled => tf!(
                    "已取消（之前验收{verdict}）",
                    "Cancelled (earlier check: {verdict})"
                ),
                // The line of the criteria says how the check went.
                Evidence::Pass if done => t!("做完了", "Done").to_owned(),
                _ => tf!("验收{verdict}", "Check: {verdict}"),
            };
            let tone = match kind {
                _ if cancelled => Tone::Muted,
                Evidence::Pass => Tone::Success,
                Evidence::Bad => Tone::Caution,
                _ => Tone::Muted,
            };
            Headline { text, tone, by }
        }
        // Such a part gets no check of its own: "no check on record" read as something forgotten.
        None if n.display_state == "done" && is_part(d, n) => Headline {
            text: t!(
                "做完了，和整个任务一起验收",
                "Done. It is checked with the whole task"
            )
            .to_owned(),
            tone: Tone::Text,
            by: None,
        },
        None => {
            // As its row says it: a subtask that waits for the person makes the whole task wait.
            let status = Rollup::new(d).status(d, n);
            let text = if n.display_state == "done" {
                t!("做完了，没有验收记录", "Done, with no check on record").to_owned()
            } else if cancelled {
                t!("已取消", "Cancelled").to_owned()
            } else {
                let now = word(d, n, status);
                tf!("还没做完：{now}", "Not done yet: {now}")
            };
            Headline {
                text,
                tone: Tone::Text,
                by: None,
            }
        }
    }
}

/// Whether its subtasks do the work of `n`, a subtask itself: it has no agent and no last words.
#[must_use]
pub fn is_part(d: &Data, n: &Node) -> bool {
    n.parent_id.is_some()
        && d.run_of(n).is_none()
        && d.children(&n.id).any(|k| k.display_state != "cancelled")
}

/// Under the answer: who wrote it, when, and what it is while the task goes on.
#[must_use]
pub fn signature(r: &Reply, done: bool, now: i64) -> String {
    let role = match r.role.as_str() {
        "leader" => t!("负责人", "leader"),
        _ => t!("执行者", "worker"),
    };
    let model = &r.model;
    let mut s = tf!("{role} {model} 写的", "written by the {role}, {model}");
    if let Some(at) = unix_seconds(&r.at) {
        s.push_str(" · ");
        s.push_str(&ago(now - at));
    }
    if !done {
        s.push_str(t!(
            " · 任务还没做完，这是到目前为止的话",
            " · the task is not done: this is where it stands"
        ));
    }
    if r.text_cut {
        s.push_str(t!(
            " · 太长，只显示开头",
            " · too long: only its start is shown"
        ));
    }
    s
}

/// The newest evidence note of the task's history: what there is to show for a task whose agent's
/// last words are gone.
#[must_use]
pub fn evidence_note(items: &[Item]) -> Option<String> {
    items
        .iter()
        .rev()
        .filter(|i| i.kind == "task.logged")
        .find_map(|i| i.text.strip_prefix("evidence: "))
        .map(str::to_owned)
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Verdicts {
    items: Vec<Verdict>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Verdict {
    stage: String,
    result: String,
    passed: Option<u32>,
    total: Option<u32>,
    summary: String,
}

/// A criterion and how the last check found it; `None`: nobody looked at it on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Criterion {
    pub mark: Option<Mark>,
    pub text: String,
}

/// The criteria, one row each: the verifier's own lines, which say what it saw, or the task's
/// acceptance when it wrote none.
#[must_use]
pub fn criteria(n: &Node, verdicts: &Value) -> Vec<Criterion> {
    let list: Verdicts = serde_json::from_value(verdicts.clone()).unwrap_or_default();
    // After commands that failed, or whose tests finished a subtask, no verifier looks: what the last
    // one saw is an earlier round's.
    let newest = list.items.first().filter(|v| v.stage != "commands");
    // The row's verdict is newer than any here, or was withdrawn: these are an old round's.
    let newest = newest.filter(|_| n.verdict.is_some());
    let checks: Vec<Check> = newest
        .map(|v| v.summary.lines().filter_map(check_line).collect())
        .unwrap_or_default();
    if !checks.is_empty() {
        return checks
            .into_iter()
            .map(|c| Criterion {
                mark: Some(c.mark),
                text: c.text,
            })
            .collect();
    }
    let all_hold = newest.is_some_and(|v| v.result == "pass" && v.passed == v.total);
    n.acceptance
        .lines()
        .map(|l| unnumbered(l.trim()))
        .filter(|l| !l.is_empty())
        .map(|l| Criterion {
            mark: all_hold.then_some(Mark::Pass),
            text: l.to_owned(),
        })
        .collect()
}

/// Why the last check did not pass, when no criterion's own row says it: a command that failed, or a
/// verifier that wrote no list. As its card says it.
#[must_use]
pub fn why(verdicts: &Value) -> Option<String> {
    let list: Verdicts = serde_json::from_value(verdicts.clone()).unwrap_or_default();
    let v = list.items.into_iter().next()?;
    let listed = v.summary.lines().any(|l| check_line(l).is_some());
    let lead = read(&v.summary).lead;
    (v.result != "pass" && !listed && !lead.is_empty()).then_some(lead)
}

/// Beside the title of the criteria: `✓ 5/5`, or how many there are before anyone looked.
#[must_use]
pub fn tally(list: &[Criterion]) -> (String, Tone) {
    let n = list.len();
    let held = list.iter().filter(|c| c.mark == Some(Mark::Pass)).count();
    if held == n {
        (format!("✓ {held}/{n}"), Tone::Success)
    } else if list.iter().all(|c| c.mark.is_none()) {
        (n.to_string(), Tone::Muted)
    } else {
        (format!("{held}/{n}"), Tone::Caution)
    }
}

/// `1. x`, `2) x`, `- x` → `x`.
fn unnumbered(l: &str) -> &str {
    let rest = l.trim_start_matches(|c: char| c.is_ascii_digit());
    if rest.len() < l.len()
        && let Some(r) = rest.strip_prefix(['.', ')', '、'])
        && r.starts_with(' ')
    {
        return r.trim_start();
    }
    l.strip_prefix("- ").unwrap_or(l)
}

/// A subtask's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sub {
    pub id: String,
    pub title: String,
    pub status: Status,
    /// The first line of what its agent ended with.
    pub said: Option<String>,
}

#[must_use]
pub fn subtasks(d: &Data, task: &str, replies: &[Reply]) -> Vec<Sub> {
    let rollup = Rollup::new(d);
    d.children(task)
        .filter(|n| !n.is_option)
        .map(|n| Sub {
            id: n.id.clone(),
            title: n.title.clone(),
            status: rollup.status(d, n),
            said: replies
                .iter()
                .find(|r| r.task_id == n.id)
                .and_then(|r| first_line(&r.text)),
        })
        .collect()
}

/// The first line with words, without the marks Markdown puts around them.
fn first_line(text: &str) -> Option<String> {
    // "## What I did" says nothing: a heading only when there is nothing else.
    let words = |headings: bool| {
        text.lines()
            .filter(|l| headings || !l.trim_start().starts_with('#'))
            .map(plain)
            .find(|l| l.chars().any(char::is_alphanumeric))
    };
    words(false).or_else(|| words(true))
}

fn plain(l: &str) -> String {
    link_words(l)
        .trim_start_matches(['#', '>', '-', '*', ' '])
        .replace("**", "")
        .replace('`', "")
        .trim()
        .to_owned()
}

/// `[README](README.md)` → `README`.
fn link_words(l: &str) -> String {
    let mut out = String::new();
    let mut rest = l;
    while let Some((before, link)) = rest.split_once('[') {
        out.push_str(before);
        let parts = link
            .split_once("](")
            .and_then(|(words, to)| Some((words, to.split_once(')')?.1)));
        if let Some((words, after)) = parts {
            out.push_str(words);
            rest = after;
        } else {
            out.push('[');
            rest = link;
        }
    }
    out + rest
}

/// The agent's Markdown with pictures as links: a page must not fetch an address an agent chose.
#[must_use]
pub fn without_images(text: &str) -> String {
    text.replace("![", "[")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::model::{Ask, Verdict as NodeVerdict};

    fn node(state: &str, acceptance: &str) -> Node {
        Node {
            id: "t_1".into(),
            title: "T".into(),
            display_state: state.into(),
            acceptance: acceptance.into(),
            ..Node::default()
        }
    }

    fn judged(result: &str, passed: u32, total: u32) -> Node {
        Node {
            verdict: Some(NodeVerdict {
                result: result.into(),
                passed: Some(passed),
                total: Some(total),
                ..NodeVerdict::default()
            }),
            ..node("done", "1. 有报告\n2. 数字有出处")
        }
    }

    #[test]
    fn the_headline_says_whether_it_holds() {
        let d = Data::default();
        let say = |n: &Node| headline(&d, n).text;
        assert_eq!(say(&judged("pass", 2, 2)), "做完了");
        assert_eq!(headline(&d, &judged("pass", 2, 2)).tone, Tone::Success);
        assert_eq!(headline(&d, &judged("fail", 1, 2)).tone, Tone::Caution);
        assert_eq!(say(&node("done", "")), "做完了，没有验收记录");
        assert!(say(&node("running", "")).starts_with("还没做完："));
        let gone = Node {
            display_state: "cancelled".into(),
            ..judged("pass", 2, 2)
        };
        assert_eq!(say(&gone), "已取消（之前验收通过 2/2）");
        assert_eq!(headline(&d, &gone).tone, Tone::Muted);
        assert_eq!(say(&node("cancelled", "")), "已取消");
    }

    /// The row said "needs you" and the page "idle" (exploratory test, 12/23).
    #[test]
    fn a_question_below_is_in_the_headline_and_in_the_row_of_its_subtask() {
        let below = |id: &str, parent: &str| Node {
            id: id.into(),
            parent_id: Some(parent.into()),
            ..node("running", "")
        };
        let mut d = Data {
            nodes: vec![below("mid", "t"), below("leaf", "mid")],
            ..Data::default()
        };
        d.loose_asks.push(Ask {
            task_id: Some("leaf".into()),
            ..Ask::default()
        });
        let root = Node {
            id: "t".into(),
            ..node("running", "")
        };
        let waits = Status::NeedsYou.label();
        assert_eq!(headline(&d, &root).text, format!("还没做完：{waits}"));
        assert_eq!(subtasks(&d, "t", &[])[0].status, Status::NeedsYou);
    }

    #[test]
    fn a_part_is_done_with_its_subtasks_and_misses_no_check() {
        let below = |id: &str, parent: &str, state: &str| Node {
            id: id.into(),
            parent_id: Some(parent.into()),
            ..node(state, "")
        };
        let mut d = Data {
            nodes: vec![below("part", "t", "done"), below("leaf", "part", "done")],
            ..Data::default()
        };
        assert_eq!(headline(&d, &d.nodes[0]).text, "做完了，和整个任务一起验收");
        assert_eq!(headline(&d, &d.nodes[1]).text, "做完了，没有验收记录");
        d.nodes[1].display_state = "cancelled".into();
        assert!(!is_part(&d, &d.nodes[0]));
    }

    #[test]
    fn criteria_carry_what_the_verifier_saw() {
        let list = |summary: &str, result: &str, passed: u32| {
            json!({"items": [
                {"stage": "verifier", "result": result, "passed": passed, "total": 2,
                 "summary": summary},
                {"stage": "commands", "result": "pass", "summary": "ok"}]})
        };
        let n = judged("partial", 1, 2);
        let c = criteria(
            &n,
            &list("- [pass] 有报告\n- [fail] 出处: 缺一个", "partial", 1),
        );
        assert_eq!(c[0].mark, Some(Mark::Pass));
        assert_eq!((c[1].mark, &*c[1].text), (Some(Mark::Fail), "出处: 缺一个"));
        let c = criteria(&n, &list("all 2 criteria hold", "pass", 2));
        assert_eq!(c.len(), 2);
        assert_eq!((c[1].mark, &*c[1].text), (Some(Mark::Pass), "数字有出处"));
        // Checked again right now, or never: no marks from an old round.
        let c = criteria(&node("running", "- 有报告"), &list("- [pass] x", "pass", 2));
        assert_eq!(
            c,
            [Criterion {
                mark: None,
                text: "有报告".into()
            }]
        );
    }

    /// "Check: failed", and under it five green ticks of the round before.
    #[test]
    fn a_failed_command_says_why_and_takes_the_marks_of_the_round_before_away() {
        let list = json!({"items": [
            {"stage": "commands", "result": "fail", "summary": "`make lint` failed:\nbad line 3"},
            {"stage": "verifier", "result": "pass", "passed": 2, "total": 2,
             "summary": "- [pass] 有报告\n- [pass] 数字有出处"}]});
        let mut by_tests = list.clone();
        by_tests["items"][0]["result"] = json!("pass");
        for (n, list) in [
            (judged("fail", 0, 2), &list),
            (judged("pass", 0, 2), &by_tests),
        ] {
            let marks = criteria(&n, list);
            assert!(marks.len() == 2 && marks.iter().all(|c| c.mark.is_none()));
        }
        let said = "检查命令 `make lint` 没过，最后输出：\n`bad line 3`";
        assert_eq!(why(&list).as_deref(), Some(said));
        let one = |result: &str, summary: &str| {
            why(&json!({"items": [{"stage": "verifier", "result": result, "summary": summary}]}))
        };
        assert_eq!(
            one("fail", "The page is blank.").as_deref(),
            Some("The page is blank.")
        );
        assert_eq!(one("fail", "- [fail] x: 少了"), None, "its row says it");
        assert_eq!(one("pass", "All good."), None);
    }

    #[test]
    fn the_criteria_in_one_word() {
        let list = |marks: &[Option<Mark>]| -> Vec<Criterion> {
            let one = |m: &Option<Mark>| Criterion {
                mark: *m,
                text: "x".into(),
            };
            marks.iter().map(one).collect()
        };
        let (pass, fail) = (Some(Mark::Pass), Some(Mark::Fail));
        assert_eq!(tally(&list(&[pass, pass])), ("✓ 2/2".into(), Tone::Success));
        assert_eq!(tally(&list(&[pass, fail])), ("1/2".into(), Tone::Caution));
        assert_eq!(tally(&list(&[None, None])), ("2".into(), Tone::Muted));
    }

    #[test]
    fn a_subtask_shows_its_first_words() {
        let mut d = Data::default();
        d.nodes.push(node("running", ""));
        d.nodes.push(Node {
            id: "t_2".into(),
            parent_id: Some("t_1".into()),
            title: "查价格".into(),
            ..node("done", "")
        });
        let r = replies(&json!({"reply": null, "subtasks": [
            {"taskId": "t_2", "text": "\n---\n## **三家**里 `A` 最便宜\n更多", "role": "worker"}]}));
        assert_eq!(r.reply, None);
        let s = subtasks(&d, "t_1", &r.subtasks);
        assert_eq!(s[0].said.as_deref(), Some("更多"), "not the heading");
        assert_eq!(
            first_line("## **三家**里 `A` 最便宜").as_deref(),
            Some("三家里 A 最便宜")
        );
    }

    #[test]
    fn the_newest_evidence_note_stands_in() {
        let i = |text: &str| Item {
            kind: "task.logged".into(),
            text: text.into(),
            ..Item::default()
        };
        let items = [i("evidence: 旧"), i("evidence: 新"), i("note: x")];
        assert_eq!(evidence_note(&items).as_deref(), Some("新"));
    }
}
