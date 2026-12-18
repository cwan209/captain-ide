//! Verdicts (§5.3): each verification of a task's work.

use captain_protocol::IdKind;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::model::{Verdict, VerdictResult, VerdictStage};
use crate::sql::{insert_row, object, resolve_id, select, to_columns, to_obj};
use crate::tx::Ctx;
use crate::{CommandOutput, Core, Result};

pub(crate) const COLUMNS: &[&str] = &[
    "id",
    "task_id",
    "run_id",
    "verifier_run_id",
    "stage",
    "result",
    "passed",
    "total",
    "summary",
    "created_at",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordVerdictParams {
    pub task_id: String,
    pub run_id: Option<String>,
    pub verifier_run_id: Option<String>,
    pub stage: VerdictStage,
    pub result: VerdictResult,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passed: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<i64>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerdictResultOut {
    pub verdict: Verdict,
}

impl Core {
    /// Store a verdict and announce it on its task (§5.3). Who may judge is checked by the caller.
    pub fn verdict_record(
        &mut self,
        ctx: &Ctx,
        p: &RecordVerdictParams,
    ) -> Result<CommandOutput<VerdictResultOut>> {
        self.command("verdict.record", ctx, p, |tx| {
            let verdict = Verdict {
                id: tx.new_id(IdKind::Verdict)?,
                task_id: resolve_id(tx.conn, IdKind::Task, &p.task_id)?,
                run_id: p.run_id.clone(),
                verifier_run_id: p.verifier_run_id.clone(),
                stage: p.stage,
                result: p.result,
                passed: p.passed,
                total: p.total,
                summary: p.summary.clone(),
                created_at: tx.now().to_owned(),
            };
            insert_row(
                tx.conn,
                "verdicts",
                &to_columns(&to_obj(&verdict)?, COLUMNS)?,
            )?;
            tx.emit(
                "task.verdict_recorded",
                "task",
                &verdict.task_id,
                object(json!({ "verdict": verdict })),
            )?;
            Ok(VerdictResultOut { verdict })
        })
    }

    /// A task's verdicts, newest first.
    pub fn verdict_list(&self, task_ref: &str) -> Result<Vec<Verdict>> {
        let id = resolve_id(&self.conn, IdKind::Task, task_ref)?;
        select(
            &self.conn,
            "SELECT id, task_id, run_id, verifier_run_id, stage, result, passed, total, summary, created_at
             FROM verdicts WHERE task_id = ?1 ORDER BY created_at DESC, id DESC",
            &[&id],
        )
    }
}
