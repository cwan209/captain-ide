//! Asks the daemon writes for itself, said to the person (#303). Bodies
//! are English and carry run ids and `capi` commands: the agents and `capi ask list` read the same text, and it
//! matches the TS daemon, so the daemon keeps it and the clients word it in Chinese, with what the
//! person can do here. An ask this file does not know shows as written.

use super::daemon_text;
use crate::store::model::{Ask, Data, WORKER_BLOCKED};
use crate::{t, tf};

/// The tail a person's note follows in a plan review body (`NOTE_MARK` in `plans/reviews.rs`).
const NOTE_MARK: &str = "\n---\n";
/// The daemon's workspace trust card (`captain/service/trust_ask.rs`, #393).
pub const TRUST_WS: &str = "Claude has not been trusted in the workspace ";
/// Both wordings of the void ask: "so its verdict is void." (until #378) and "so the verdict is
/// void." (verify/service.rs since #378, which also blames the verifier or the worker).
const VOID: &str = "verdict is void.";
/// Where a void ask says the changes are (`verify/service/changed.rs`).
const KEPT_ON: &str = " as changed are on branch ";

/// True for the stuck ask a voided verdict leaves: the node's PASS no longer counts (#304).
#[must_use]
pub fn is_void(a: &Ask) -> bool {
    a.state == "open" && a.body.contains(VOID)
}

/// True while a voided verdict of task `id` waits for the person: its PASS must not show.
#[must_use]
pub fn voided(d: &Data, id: &str) -> bool {
    d.asks()
        .any(|a| a.task_id.as_deref() == Some(id) && is_void(a))
}

/// Added to either when the person had denied the worker a permission.
const DENIED: &str = " The person had denied it a permission.";
const LAST_WORDS: &str = "Its last words:\n";
const DECIDE: &str = "\nDecide: ";

/// True for the ask a worker leaves when it stopped twice without handing over or asking, or set
/// its task blocked.
#[must_use]
pub fn is_handover(a: &Ask) -> bool {
    a.worker_stopped()
}

/// True for the ask a worker leaves when it set its task blocked.
#[must_use]
pub fn is_blocked(a: &Ask) -> bool {
    a.body.contains(WORKER_BLOCKED)
}

/// What a stopped worker said last, between the daemon's frame and its `capi` advice (ids and
/// commands are for agents).
#[must_use]
pub fn last_words(a: &Ask) -> &str {
    a.body
        .split_once(LAST_WORDS)
        .map_or("", |(_, rest)| {
            rest.rsplit_once(DECIDE).map_or(rest, |(l, _)| l)
        })
        .trim()
}

/// The body in the person's words, or `None` to show it as written.
#[must_use]
pub fn person_text(a: &Ask) -> Option<String> {
    let body = captain_protocol::renamed(&a.body);
    let b = &*body;
    if is_handover(a) {
        let last = last_words(a);
        // What to do about it is on the buttons, so the text does not say it again.
        let head = if b.contains(DENIED) {
            t!(
                "你没允许它要的权限，它就停在这里了。它说：",
                "You did not allow what it asked for, so it stopped here. It says:"
            )
        } else if is_blocked(a) {
            t!("agent 卡住了。它说：", "The agent is stuck. It says:")
        } else {
            t!(
                "agent 停下来了，没说做没做完。它最后说：",
                "The agent stopped without saying whether it is done. Its last words:"
            )
        };
        return Some(format!("{head}\n{last}"));
    }
    if b.contains(VOID) {
        let text = t!(
            "检查过程中任务的文件变了，所以这次结论不算数。看一眼有没有不该有的改动，\
                 再点「重新验收」。",
            "The task's files changed while they were being checked, so this verdict does not \
                 count. Look for changes that should not be there, then click “Re-check”."
        );
        // What Captain had begun to undo is on a branch: the person's own edits may be there.
        let kept = b
            .split_once(KEPT_ON)
            .and_then(|(_, r)| r.split_once(". "))
            .map(|(branch, _)| {
                tf!(
                    "\nQuoll 没能把文件全部还原，改过的内容存在分支 {branch} 上。",
                    "\nQuoll could not put every file back; the changes are on the branch {branch}."
                )
            });
        return Some(format!("{text}{}", kept.unwrap_or_default()));
    }
    if let Some(rest) = b.strip_prefix(TRUST_WS) {
        let ws = rest.split(", so Quoll cannot start").next().unwrap_or(rest);
        return Some(tf!(
            "Claude 还没信任工作区 {ws}，Quoll 起不来。点「回答」（A）写「信任」，就替你信任这个文件夹；\
             也可以自己在那里开一次 claude，选 Yes, I trust this folder。",
            "Claude does not trust the workspace {ws} yet, so Quoll cannot start. Click “Answer” \
             (A) and write “trust” to trust this folder for you; or open claude there once \
             yourself and choose Yes, I trust this folder."
        ));
    }
    // "when Captain stopped" until #4xx, "when the Captain daemon stopped" since.
    if a.kind == "interrupted"
        || (b.starts_with("Run ") && b.contains("Quoll") && b.contains(" stopped"))
    {
        return interrupted(b);
    }
    if b.starts_with("Plan draft \"") {
        // The heading already says a plan waits, and the task's name stands beside it.
        let next = t!(
            "看过、批准后才开始运行。",
            "Nothing runs until you read it and approve."
        );
        // Written by an agent as "I": say who that is.
        let who = if a.author == "captain" {
            "Quoll"
        } else {
            t!("写计划的 agent", "The agent that wrote it")
        };
        let note = a.body.split_once(NOTE_MARK).map_or("", |(_, n)| n.trim());
        let (note, warnings) = plan_note(note);
        let mut out = next.to_owned();
        for w in warnings {
            out.push('\n');
            out.push_str(w);
        }
        if !note.is_empty() {
            out.push_str(&tf!("\n{who}：{note}", "\n{who}: {note}"));
        }
        return Some(out);
    }
    // The mark is Captain's, the rest is the command and the agent's words for it: left as written.
    if let Some(rest) = b.strip_prefix(super::card::OUTSIDE_SANDBOX) {
        return Some(tf!(
            "⚠ 运行时不受任务的限制：{rest}",
            "⚠ Runs without the task's limits: {rest}"
        ));
    }
    b.strip_prefix(super::card::STOPPED).map(str::to_owned)
}

/// How the daemon ends the note of a plan that lacks its introduction (`plans/reviews/gaps.rs`).
const PLAN_GAPS: &str = "This plan is not complete: its leader left out what helps you to read it.";
/// The same for a plan with too many tasks on one level; the rest of the sentence varies.
const PLAN_WIDE: &str = "This plan has more than four tasks side by side";

/// The note of a plan's submitter, and what the daemon warns of below it, in the app's language.
#[must_use]
pub fn plan_note(note: &str) -> (&str, Vec<&'static str>) {
    let mut said = note.trim();
    let mut warnings = Vec::new();
    loop {
        let (above, last) = said.rsplit_once("\n\n").unwrap_or(("", said));
        let warning = if last == PLAN_GAPS {
            t!(
                "这份计划不完整：帮你读懂它的介绍或图没写全。",
                "The plan is not complete: the introduction or drawings that help you read it are missing."
            )
        } else if last.starts_with(PLAN_WIDE) {
            t!(
                "这份计划有一层超过四个任务，没有分组。",
                "More than four tasks stand side by side in this plan, in no groups."
            )
        } else {
            return (said, warnings);
        };
        warnings.insert(0, warning);
        said = above.trim_end();
    }
}

/// The same from an older Captain, whose cards stay open over an update: the reason was in brackets
/// or left out.
const NOT_STARTED_OLD: [&str; 2] = [
    "and starting it again failed (",
    "; starting it failed. Start it again",
];

/// The daemon could not start the agent after a restart; the reason follows.
const NOT_STARTED: [&str; 3] = [
    "; resuming it failed: ",
    "; starting it failed: ",
    ", and starting it again failed: ",
];

/// What became of a run that was going when Captain stopped (`runs/service.rs` recovery).
fn interrupted(b: &str) -> Option<String> {
    if let Some((_, why)) = NOT_STARTED.iter().find_map(|m| b.split_once(m)) {
        let (why, how) = daemon_text::cause(why.split(" Start it again").next().unwrap_or(why));
        let how = how.map_or_else(String::new, |h| format!("\n{h}"));
        return Some(tf!(
            "Quoll 重启后，这个任务的 agent 没能再启动：{why}。{how}\n解决后重新启动它，或者重启 Quoll 后台，它会再试一次。",
            "After Quoll restarted, this task's agent could not be started: {why}.{how}\nOnce that is settled, start it again, or restart Quoll's daemon: it tries once more then."
        ));
    }
    let text = if b.contains("safe mode") {
        t!(
            "Quoll 后台连续崩溃，进了安全模式，这个任务的 agent 没有接着跑。点窗口顶部的“重启”，它会接着跑。",
            "Quoll's background service crashed repeatedly and is in safe mode, so this task's agent was not resumed. Click “restart” at the top of the window: the agent carries on then."
        )
    } else if b.contains("resuming it failed")
        || b.contains("cannot be resumed")
        || NOT_STARTED_OLD.iter().any(|m| b.contains(m))
    {
        t!(
            "Quoll 重启时这个任务的 agent 正在工作，重启后没能接着跑。需要重新启动它。",
            "This task's agent was working when Quoll restarted and could not be resumed. Start it again."
        )
    } else if b.contains("background processes are gone") {
        t!(
            "Quoll 重启时这个任务的 agent 正在后台跑东西。会话已经接上，但后台进程没了，留意它是否需要重跑。",
            "This task's agent was running something in the background when Quoll restarted. The session is back, but the background processes are gone; check whether they need to run again."
        )
    } else if b.contains(" was resumed as ") {
        t!(
            "Quoll 重启时这个任务的 agent 正在工作。会话已经接上继续跑，但当时那一步可能没做完，留意一下结果。",
            "This task's agent was working when Quoll restarted. The session is back and running, but that step may not have finished; check the result."
        )
    } else {
        // Never a guess that it goes on: the daemon's own words.
        return None;
    };
    Some(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_daemon_still_says_so_when_an_agent_did_not_start() {
        // The reason comes after the ": ", from `not_started.rs`.
        let [resumed, started, never] = NOT_STARTED.map(|m| m.trim_end_matches(": "));
        daemon_text::testkit::daemon_writes(&[
            ("runs/service/recovery.rs", &[resumed]),
            ("runs/service/quiet_resume.rs", &[started]),
            ("runs/service/never_started.rs", &[never]),
        ]);
    }

    fn ask(body: &str) -> Ask {
        Ask {
            id: "a_1".into(),
            body: body.into(),
            state: "open".into(),
            ..Ask::default()
        }
    }

    #[test]
    fn known_daemon_asks_read_in_chinese_without_ids_or_commands() {
        for body in [
            "A verifier changed the worktree of t_503c14e8 (its HEAD or files differ from when it started), so its verdict is void. Look at `git status` there, undo what it did, and verify again (`capi task verify t_503c14e8`).",
            "The worktree of t_503c14e8 changed while it was being verified (its HEAD or files differ from when the check started), so the verdict is void. The verifier or the worker changed it: look at `git status` and `git log` there, undo what should not be there, and verify again (`capi task verify t_503c14e8`).",
            "Run r_01a2 was working when Quoll stopped. Its session was resumed as r_01a3, but the step in progress may not have finished.",
            "Run r_01a2 was idle with background work running when Quoll stopped. Its session was resumed as r_01a3; the background processes are gone.",
            "Run r_01a2 was working when Quoll stopped; resuming it failed. Start it again.",
            "Run r_01a2 was working when Quoll stopped and cannot be resumed. Start it again.",
            "Run r_01a2 was working when Quoll stopped. Quoll is in safe mode after repeated crashes and resumed nothing. Once the cause is fixed, restart it with `capi daemon restart`: the run then carries on.",
            "Plan draft \"写示例\" waits for your review.\nApprove: capi plan approve t_1 --expect-version <v>. Send it back to Quoll with a note: capi ask answer <this ask> --text \"...\".\n---\n先看批次 2",
        ] {
            let t = person_text(&ask(body)).unwrap_or_default();
            assert!(!t.is_empty(), "{body}");
            assert!(
                !t.contains("capi") && !t.contains("r_01") && !t.contains("t_5"),
                "{t}"
            );
        }
        let plan = person_text(&ask(
            "Plan draft \"写示例\" waits for your review.\nx\n---\n先看批次 2",
        ));
        assert_eq!(
            plan.as_deref(),
            Some("看过、批准后才开始运行。\n写计划的 agent：先看批次 2")
        );
        // The daemon's warning is not said by the agent.
        let bare = "Plan draft \"写示例\" waits for your review.\nx\n---\n";
        let short = "看过、批准后才开始运行。\n这份计划不完整：帮你读懂它的介绍或图没写全。";
        for (note, more) in [("", ""), ("先看批次 2\n\n", "\n写计划的 agent：先看批次 2")]
        {
            let plan = person_text(&ask(&format!("{bare}{note}{PLAN_GAPS}")));
            assert_eq!(plan, Some(format!("{short}{more}")));
            let plan = person_text(&ask(&format!(
                "{bare}{note}{PLAN_GAPS}\n\n{PLAN_WIDE}, in no groups."
            )));
            let wide = "\n这份计划有一层超过四个任务，没有分组。";
            assert_eq!(plan, Some(format!("{short}{wide}{more}")));
        }
        daemon_text::testkit::daemon_writes(&[("plans/reviews/gaps.rs", &[PLAN_GAPS, PLAN_WIDE])]);
        assert_eq!(person_text(&ask("用哪个域名？")), None);
        let trust = person_text(&ask(
            "Claude has not been trusted in the workspace /w/x, so Quoll cannot start. Answer `trust` to trust this folder for Claude, or open `claude` there once and choose \"Yes, I trust this folder\".",
        ))
        .unwrap_or_default();
        assert!(trust.contains("/w/x") && trust.contains("信任"), "{trust}");
        // Where the changes are, if Captain could not put every file back.
        let kept = person_text(&ask("The worktree of t_1 changed, so the verdict is void. Quoll could not put it all back; `a.rs` as changed are on branch captain/kept-1. You, the verifier or the worker changed it."))
            .unwrap_or_default();
        assert!(kept.contains("分支 captain/kept-1 上"), "{kept}");
        assert!(is_void(&ask("… so its verdict is void. …")));
        // The daemon's wording since #378 (dogfood r4: the card showed raw English and the tree PASS).
        assert!(is_void(&ask(
            "… so the verdict is void. The verifier or the worker …"
        )));
    }
}
