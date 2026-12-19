//! `task.report`: where a task's time and tokens went, its subtree included. Captain's own records
//! (runs, asks, worktree events) give the frame; each run's session log, read back through its
//! adapter, gives the model turns and tool calls inside it.

use std::collections::BTreeMap;
use std::sync::Arc;

use captain_adapters::{Adapter, ClaudeCode};
use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;
use serde_json::Value;

use crate::domain::{Call, Domain, Registry};
use crate::runtime::Runtime;
use crate::store::Store;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReportParams {
    pub id: String,
    pub max_segments_per_run: Option<usize>,
}

pub struct Report {
    #[allow(dead_code)]
    rt: Arc<Runtime>,
    #[allow(dead_code)]
    store: Arc<Store>,
    #[allow(dead_code)]
    adapters: BTreeMap<String, Arc<dyn Adapter>>,
}

impl std::fmt::Debug for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Report").finish_non_exhaustive()
    }
}

impl Report {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>) -> Arc<Self> {
        let claude: Arc<dyn Adapter> = Arc::new(ClaudeCode::new());
        let adapters = BTreeMap::from([(claude.id().to_owned(), claude)]);
        Arc::new(Self {
            rt,
            store,
            adapters,
        })
    }

    pub fn report(&self, _p: &ReportParams) -> Result<Value, CaptainError> {
        Err(CaptainError::new(
            ErrorCode::Internal,
            "task.report is not built yet",
        ))
    }
}

impl Domain for Report {
    fn name(&self) -> &'static str {
        "report"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let me = Arc::clone(&self);
        reg.sync("task.report", move |p: ReportParams, _: &Call| {
            me.report(&p)
        })?;
        Ok(())
    }
}
