//! Tells clients that an agent works on something else now (1.59). What it is stands in no table:
//! the daemon holds it, and after a restart the agent's next tool call says it again.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::runs::find_run;
use crate::error::not_found;
use crate::model::RunActivity;
use crate::sql::object;
use crate::tx::Ctx;
use crate::{CommandOutput, Core, Result};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityParams {
    pub id: String,
    /// None: it is no longer known.
    pub activity: Option<RunActivity>,
}

impl Core {
    pub fn run_activity_changed(
        &mut self,
        ctx: &Ctx,
        p: &ActivityParams,
    ) -> Result<CommandOutput<ActivityParams>> {
        self.command("run.activity_changed", ctx, p, |tx| {
            let run = find_run(tx.conn, &p.id)?
                .ok_or_else(|| not_found(format!("run not found: {}", p.id)))?;
            tx.emit(
                "run.activity_changed",
                "run",
                &run.run.id,
                object(json!({ "activity": p.activity })),
            )?;
            Ok(p.clone())
        })
    }
}
