//! Writing to a task's agent from the box under its terminal, also after its run ended (Luke
//! 12/21: "Once a task is marked done, no way to send message to it"). The daemon resumes the
//! session on `run.send`; what it may do there depends only on the task's state
//! (`captain-daemon` `runs/service/follow_up.rs`), so the page says which of the two it will be.

use serde_json::json;

use super::menu::calls::Call;
use crate::store::model::{Node, Run};
use crate::t;

/// What a message from the box does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Talk {
    /// To the running agent.
    Live,
    /// The task is finished: a question. The answer changes nothing and the task stays finished;
    /// a second button reopens it instead.
    Ask,
    /// Its run ended with the task still to do: the session goes on where it stopped.
    Continue,
}

/// `None`: nobody would get the message, so there is no box.
#[must_use]
pub fn talk(n: &Node, r: &Run, ended: bool) -> Option<Talk> {
    let agent = matches!(r.role.as_str(), "worker" | "leader")
        && [&n.current_run_id, &n.leader_run_id, &n.picked_run_id].contains(&&Some(r.id.clone()));
    let open = n.archived_at.is_none() && n.phase == "approved";
    // Stopped while it wrote the plan, it goes on with that.
    let plans = n.archived_at.is_none() && n.phase == "draft" && r.role == "leader";
    if agent && open && finished(n) {
        Some(Talk::Ask)
    } else if !ended {
        Some(Talk::Live)
    } else if agent && (open || plans) && n.intent == "todo" {
        Some(Talk::Continue)
    } else {
        None
    }
}

fn finished(n: &Node) -> bool {
    matches!(n.intent.as_str(), "done" | "cancelled")
}

/// What the line over the box says; a live run needs none. `picked`: the run made the version picked
/// from an eval, whose conversation cannot go on (`runs/service/follow_up.rs`).
#[must_use]
pub fn line(talk: Talk, picked: bool) -> Option<&'static str> {
    match talk {
        Talk::Ask if picked => Some(t!(
            "回车只是提问：新的 agent 看着选中的这份改动回答，不改文件，任务状态不变。要它再改，点右边。",
            "Enter only asks: a new agent answers from the version you picked and changes nothing. To have it change something, use the button."
        )),
        Talk::Continue if picked => Some(t!(
            "点「接着做」或发消息，新的 agent 会在选中的这份改动上继续做。",
            "Go on, or a message, starts a new agent that works on from the version you picked."
        )),
        Talk::Live => None,
        Talk::Ask => Some(t!(
            "回车只是提问：它接着原来的对话回答，不改文件，任务状态不变。要它再改，点右边。",
            "Enter only asks: it answers from its earlier conversation and changes nothing. To have it change something, use the button."
        )),
        Talk::Continue => Some(t!(
            "这次运行停了。点「接着做」或发消息，它会接着原来的对话继续做。",
            "This run stopped. Go on, or a message, picks its conversation up again and the work goes on."
        )),
    }
}

/// The calls that send `text`; `reopen` puts a finished task back in todo first, so its agent can
/// work and the result is verified again.
#[must_use]
pub fn calls(talk: Talk, n: &Node, run: &str, text: &str, reopen: bool) -> Vec<Call> {
    let ok = match (talk, reopen) {
        (Talk::Live, _) => "",
        (_, true) => t!(
            "已重新打开并发送，它做完会重新验收",
            "Reopened and sent; the task is verified again when it's done"
        ),
        _ if n.picked_run_id.as_deref() == Some(run) => {
            t!("已发送，新的 agent 会看", "Sent to a new agent")
        }
        // Without "…": that marks a line as waiting for its outcome, and this one is the outcome.
        // It stayed up for good (exploratory test 12/23).
        _ => t!(
            "已发送，它会接着原来的对话",
            "Sent; it goes on with its earlier conversation"
        ),
    };
    let mut out = Vec::new();
    if reopen {
        out.push(Call::new(
            "task.update",
            json!({"id": n.id, "expectVersion": n.version, "patch": {"intent": "todo"}}),
            "",
        ));
    }
    out.push(Call::new("run.send", json!({"id": run, "text": text}), ok));
    out
}

/// What the terminal's title adds about a session answering about a finished task: that it can
/// only answer, and that it is a new one when the old could not be resumed. Nothing about the run
/// that was working when the person finished the task: it is being stopped, and answers nobody.
#[must_use]
pub fn title_note(n: &Node, r: &Run) -> Option<&'static str> {
    if !finished(n) || !matches!(r.role.as_str(), "worker" | "leader") {
        return None;
    }
    // The task changes last when it is finished; starting a run does not change it.
    if let (Some(run), Some(task)) = (&r.created_at, &n.updated_at)
        && run < task
    {
        return None;
    }
    Some(if r.resumed_from.is_some() {
        t!("只读，在回答你", "read-only, answering you")
    } else {
        t!(
            "只读，新会话（原来的对话恢复不了）",
            "read-only, new session (the earlier conversation could not be resumed)"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{node, with_run};
    use super::*;
    use crate::store::model::Data;
    use crate::views::settings::browser;

    fn of(intent: &str, role: &str, ended: bool) -> Option<Talk> {
        let mut d = Data {
            nodes: vec![node("t_1", None)],
            ..Data::default()
        };
        with_run(&mut d, "t_1", "r_1", "sonnet");
        let mut r = d.runs.get("r_1").cloned().unwrap_or_default();
        r.role = role.into();
        d.nodes[0].intent = intent.into();
        talk(&d.nodes[0], &r, ended)
    }

    #[test]
    fn the_tasks_state_says_what_a_message_does() {
        for i in ["done", "cancelled"] {
            assert_eq!(of(i, "worker", true), Some(Talk::Ask));
            assert_eq!(of(i, "leader", false), Some(Talk::Ask));
        }
        assert_eq!(of("todo", "worker", true), Some(Talk::Continue));
        assert_eq!(of("todo", "worker", false), Some(Talk::Live));
        // Paused, being judged, or a run nobody can write to once it ended.
        assert_eq!(of("blocked", "worker", true), None);
        assert_eq!(of("verify", "worker", true), None);
        assert_eq!(of("done", "verifier", true), None);
    }

    #[test]
    fn the_version_picked_from_an_eval_takes_a_message() {
        let mut n = node("t_1", None);
        n.intent = "done".into();
        let run = Run {
            id: "r_1".into(),
            role: "worker".into(),
            variant: Some(1),
            ..Run::default()
        };
        assert_eq!(talk(&n, &run, true), None, "another version");
        n.picked_run_id = Some("r_1".into());
        assert_eq!(talk(&n, &run, true), Some(Talk::Ask));
        for t in [Talk::Ask, Talk::Continue] {
            assert!(line(t, true).is_some_and(|l| l.contains("新的 agent")));
            assert!(line(t, false).is_some_and(|l| l.contains("原来的对话")));
        }
    }

    #[test]
    fn reopening_comes_before_the_message() {
        let n = node("t_1", None);
        let c = calls(Talk::Ask, &n, "r_1", "hi", true);
        let methods: Vec<_> = c.iter().map(|c| c.method).collect();
        assert_eq!(methods, ["task.update", "run.send"]);
        assert_eq!(c[0].params["patch"]["intent"], "todo");
        assert_eq!(calls(Talk::Ask, &n, "r_1", "hi", false).len(), 1);
    }

    #[test]
    fn what_a_sent_message_says_is_no_waiting_line() {
        let n = node("t_1", None);
        for (talk, reopen) in [
            (Talk::Ask, false),
            (Talk::Ask, true),
            (Talk::Continue, false),
        ] {
            let calls = calls(talk, &n, "r_1", "hi", reopen);
            let said = &calls.last().unwrap().ok;
            assert!(!browser::is_pending(said), "{said}");
        }
    }

    /// Marked done while its agent worked: for the seconds until that is stopped the title said
    /// "a new session, the old conversation is lost" (found 12/23).
    #[test]
    fn a_leader_stopped_while_it_planned_goes_on_and_its_draft_has_no_worker_to() {
        let of = |role: &str| {
            let mut n = node("t_1", None);
            n.phase = "draft".into();
            n.leader_run_id = Some("r_1".into());
            let run = Run {
                id: "r_1".into(),
                role: role.into(),
                ..Run::default()
            };
            talk(&n, &run, true)
        };
        assert_eq!(of("leader"), Some(Talk::Continue));
        assert_eq!(of("worker"), None);
    }

    #[test]
    fn a_run_from_before_the_task_was_finished_answers_nobody() {
        let mut n = node("t_1", None);
        n.intent = "done".into();
        n.updated_at = Some("2026-12-23T06:10:00.000Z".into());
        let run = |at: &str| Run {
            role: "worker".into(),
            created_at: Some(at.into()),
            ..Run::default()
        };
        assert_eq!(title_note(&n, &run("2026-12-23T06:09:00.000Z")), None);
        let new = title_note(&n, &run("2026-12-23T06:11:00.000Z"));
        assert!(new.is_some_and(|t| t.contains("新会话")));
    }
}
