//! A failed check whose worker was told to mend it makes no card (`verify/service/judge.rs`). When
//! that worker stops without handing the task over again, the person hears of the failure after all.

use captain_core::{
    AskKind, AskListParams, Core, CreateAskParams, Run, Task, Verdict, VerdictResult,
};
use captain_protocol::CaptainError;

use crate::domains::text::clip;
use crate::domains::verify::service::{answers::ACCEPT, judge::headline};

/// The task's last check, when it failed and no card said so.
pub(super) fn untold(c: &Core, task_id: &str) -> Result<Option<Verdict>, CaptainError> {
    // The newest comes first.
    let Some(v) = c.verdict_list(task_id)?.into_iter().next() else {
        return Ok(None);
    };
    if v.result == VerdictResult::Pass {
        return Ok(None);
    }
    let asks = c.ask_all(&AskListParams {
        task_id: Some(task_id.to_owned()),
        ..AskListParams::default()
    })?;
    // Answered or dismissed, the person knows.
    let said =
        |a: &captain_core::Ask| a.kind == AskKind::VerifyFail && a.created_at >= v.created_at;
    Ok((!asks.iter().any(said)).then_some(v))
}

/// The card the check would have made, with what the worker said when it stopped.
pub(super) fn card(task: &Task, run: &Run, v: &Verdict, last: &str) -> CreateAskParams {
    let last = clip(last.trim(), 800);
    CreateAskParams {
        body: format!(
            "{}:\n{}\n\nIts worker was told and stopped without handing it over again. Its last words:\n{last}",
            headline(&task.title, v),
            v.summary
        ),
        task_id: Some(task.id.clone()),
        run_id: Some(run.id.clone()),
        kind: Some(AskKind::VerifyFail),
        route_to: Some("user".into()),
        options: vec![ACCEPT.into()],
        ..CreateAskParams::default()
    }
}
