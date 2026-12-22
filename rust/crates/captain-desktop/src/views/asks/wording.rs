//! Asks the daemon writes for itself, said to the person (#303). Ported from the TUI's
//! `panel/task/askview.rs` (the desktop does not link captain-cli); keep the two in step. Bodies
//! are English and carry run ids and `capi` commands: the agents and `capi ask list` read the same text, and it
//! matches the TS daemon, so the daemon keeps it and the clients word it in Chinese, with what the
//! person can do here. An ask this file does not know shows as written.

use crate::store::model::{Ask, Data};
use crate::{t, tf};

/// The tail a person's note follows in a plan review body (`NOTE_MARK` in `plans/reviews.rs`).
const NOTE_MARK: &str = "\n---\n";
/// The daemon's workspace trust card (`captain/service/trust_ask.rs`, #393).
pub const TRUST_WS: &str = "Claude has not been trusted in the workspace ";
/// Both wordings of the void ask: "so its verdict is void." (until #378) and "so the verdict is
/// void." (verify/service.rs since #378, which also blames the verifier or the worker).
const VOID: &str = "verdict is void.";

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

/// The worker-handover ask (`scheduler/worker_handover.rs`, #623).
const HANDOVER: &str = " ended its turn twice without handing the task over or asking anything.";
/// The same ask when the worker set its task blocked itself.
const BLOCKED: &str = " set the task blocked: it could not finish it.";
const LAST_WORDS: &str = "Its last words:\n";
const DECIDE: &str = "\nDecide: ";

/// True for the ask a worker leaves when it stopped twice without handing over or asking, or set
/// its task blocked.
#[must_use]
pub fn is_handover(a: &Ask) -> bool {
    a.body.contains(HANDOVER) || is_blocked(a)
}

/// True for the ask a worker leaves when it set its task blocked.
#[must_use]
pub fn is_blocked(a: &Ask) -> bool {
    a.body.contains(BLOCKED)
}

/// The body in the person's words, or `None` to show it as written.
#[must_use]
pub fn person_text(a: &Ask) -> Option<String> {
    let b = a.body.as_str();
    if is_handover(a) {
        // Its last words, between the daemon's frame and its `capi` advice (ids and commands are
        // for agents).
        let last = b
            .split_once(LAST_WORDS)
            .map_or("", |(_, rest)| {
                rest.rsplit_once(DECIDE).map_or(rest, |(l, _)| l)
            })
            .trim();
        if b.contains(BLOCKED) {
            return Some(tf!(
                "任务没完成，worker 卡住了。它说：\n{last}\n\n告诉它怎么继续就「回复它」（A）；这样就够了就「交给验收」（V）；不要它了就「停止」（S）。",
                "Not done: the worker is blocked. It says:\n{last}\n\nTo tell it how to go on, “Reply” (A); if this is enough, “Hand to verify” (V); if you don't want it, “Stop” (S)."
            ));
        }
        return Some(tf!(
            "worker 两次停下来，既没把任务交给验收，也没提问。它最后说：\n{last}\n\n             活干完了就「交给验收」（V）；缺什么就「回复它」（A）；不要它了就「停止」（S）。",
            "The worker stopped twice without handing the task to verify or asking anything. Its last words:\n{last}\n\nIf the work is done, “Hand to verify” (V); if something is missing, “Reply” (A); if you don't want it, “Stop” (S)."
        ));
    }
    if b.contains(VOID) {
        return Some(
            t!(
                "验收作废：验收进行中这个任务的工作区变了（提交或文件跟开始时不一样，verifier 或 worker 改的），\
                 所以这次结论不算数。看一眼工作区有没有不该有的改动，然后点「重新验收」（T）。",
                "Acceptance void: this task's workspace changed while acceptance ran (commits or \
                 files differ from the start, changed by the verifier or the worker), so this \
                 verdict does not count. Check the workspace for changes that should not be there, \
                 then click “Re-check” (T)."
            )
            .into(),
        );
    }
    if let Some(rest) = b.strip_prefix(TRUST_WS) {
        let ws = rest
            .split(", so Captain cannot start")
            .next()
            .unwrap_or(rest);
        return Some(tf!(
            "Claude 还没信任工作区 {ws}，Captain 起不来。点「回答」（A）写「信任」，就替你信任这个文件夹；\
             也可以自己在那里开一次 claude，选 Yes, I trust this folder。",
            "Claude does not trust the workspace {ws} yet, so Captain cannot start. Click “Answer” \
             (A) and write “trust” to trust this folder for you; or open claude there once \
             yourself and choose Yes, I trust this folder."
        ));
    }
    // "when Captain stopped" until #4xx, "when the Captain daemon stopped" since.
    if a.kind == "interrupted"
        || (b.starts_with("Run ") && b.contains("Captain") && b.contains(" stopped"))
    {
        return Some(interrupted(b).into());
    }
    if let Some(rest) = b.strip_prefix("Plan draft \"") {
        let title = rest
            .split("\" waits for your review")
            .next()
            .unwrap_or(rest);
        let note = b
            .split_once(NOTE_MARK)
            .map(|(_, n)| tf!("\n说明：{}", "\nNote: {}", n.trim()))
            .unwrap_or_default();
        return Some(tf!(
            "计划草稿「{title}」等你审。{note}",
            "Plan draft “{title}” waits for your review.{note}"
        ));
    }
    None
}

/// What became of a run that was going when Captain stopped (`runs/service.rs` recovery).
fn interrupted(b: &str) -> &'static str {
    if b.contains("safe mode") {
        t!(
            "captaind 连续崩溃，进了安全模式，这个任务的 agent 没有被接着跑。查清崩溃原因后重启 captaind。",
            "captaind crashed repeatedly and went into safe mode; this task's agent was not resumed. Find the cause of the crashes, then restart captaind."
        )
    } else if b.contains("resuming it failed") || b.contains("cannot be resumed") {
        t!(
            "captaind 重启时这个任务的 agent 正在工作，重启后没能接着跑。需要重新启动它。",
            "This task's agent was working when captaind restarted and could not be resumed. Start it again."
        )
    } else if b.contains("background processes are gone") {
        t!(
            "captaind 重启时这个任务的 agent 正在后台跑东西。会话已经接上，但后台进程没了，留意它是否需要重跑。",
            "This task's agent was running something in the background when captaind restarted. The session is back, but the background processes are gone; check whether they need to run again."
        )
    } else {
        t!(
            "captaind 重启时这个任务的 agent 正在工作。会话已经接上继续跑，但当时那一步可能没做完，留意一下结果。",
            "This task's agent was working when captaind restarted. The session is back and running, but that step may not have finished; check the result."
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            "Run r_01a2 was working when Captain stopped. Its session was resumed as r_01a3, but the step in progress may not have finished.",
            "Run r_01a2 was idle with background work running when Captain stopped. Its session was resumed as r_01a3; the background processes are gone.",
            "Run r_01a2 was working when Captain stopped; resuming it failed. Start it again.",
            "Run r_01a2 was working when Captain stopped and cannot be resumed. Start it again.",
            "Run r_01a2 was working when Captain stopped. Captain is in safe mode after repeated crashes and resumed nothing; restart it with `capi daemon restart` once the cause is fixed.",
            "Plan draft \"写示例\" waits for your review.\nApprove: capi plan approve t_1 --expect-version <v> (TUI: y). Send it back to Captain with a note: capi ask answer <this ask> --text \"...\" (TUI: n).\n---\n先看批次 2",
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
            Some("计划草稿「写示例」等你审。\n说明：先看批次 2")
        );
        assert_eq!(person_text(&ask("用哪个域名？")), None);
        let trust = person_text(&ask(
            "Claude has not been trusted in the workspace /w/x, so Captain cannot start. Answer `trust` to trust this folder for Claude, or open `claude` there once and choose \"Yes, I trust this folder\".",
        ))
        .unwrap_or_default();
        assert!(trust.contains("/w/x") && trust.contains("信任"), "{trust}");
        assert!(is_void(&ask("… so its verdict is void. …")));
        // The daemon's wording since #378 (dogfood r4: the card showed raw English and the tree PASS).
        assert!(is_void(&ask(
            "… so the verdict is void. The verifier or the worker …"
        )));
    }
}
