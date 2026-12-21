//! The daemon calls the trial tab makes, as data: the view sends them through the app's store and
//! hands each answer back with the request it answers, so the tab's logic tests without a daemon.

use serde_json::{Value, json};

use super::launch::Spec;
use crate::t;

#[derive(Debug, Clone, PartialEq)]
pub enum Req {
    List {
        task: String,
    },
    Show {
        trial: String,
    },
    Presets,
    Stats,
    /// `trial.start` as a dry run: the estimate, no worktree, no spend.
    Estimate {
        task: String,
        spec: Spec,
    },
    Start {
        task: String,
        spec: Spec,
    },
    /// One variant against its base (`b` none), against the task's own work (`b` 0) or two against
    /// each other; with `path`, that file's
    /// patch (`trial.diff` gives whole patches only per path, like `code.diff`).
    Diff {
        trial: String,
        a: u32,
        b: Option<u32>,
        path: Option<String>,
    },
    Pick {
        trial: String,
        variant: u32,
        reason: String,
    },
    Stop {
        trial: String,
    },
}

impl Req {
    #[must_use]
    pub fn method(&self) -> &'static str {
        match self {
            Self::List { .. } => "trial.list",
            Self::Show { .. } => "trial.show",
            Self::Presets => "trial.presets",
            Self::Stats => "trial.stats",
            Self::Estimate { .. } | Self::Start { .. } => "trial.start",
            Self::Diff { .. } => "trial.diff",
            Self::Pick { .. } => "trial.pick",
            Self::Stop { .. } => "trial.stop",
        }
    }

    #[must_use]
    pub fn params(&self) -> Value {
        match self {
            Self::List { task } => json!({"taskId": task}),
            Self::Show { trial } | Self::Stop { trial } => json!({"trialId": trial}),
            Self::Presets | Self::Stats => json!({}),
            Self::Estimate { task, spec } | Self::Start { task, spec } => spec.params(task),
            Self::Diff { trial, a, b, path } => {
                let mut p = json!({"trialId": trial, "a": a});
                if let Some(o) = p.as_object_mut() {
                    // #0 is the task's own work, asked for by flag rather than by number.
                    match b {
                        Some(0) => {
                            o.insert("original".into(), json!(true));
                        }
                        Some(b) => {
                            o.insert("b".into(), json!(b));
                        }
                        None => {}
                    }
                    if let Some(path) = path {
                        o.insert("path".into(), json!(path));
                    }
                }
                p
            }
            Self::Pick {
                trial,
                variant,
                reason,
            } => json!({"trialId": trial, "variant": variant, "reason": reason}),
        }
    }

    /// What the tab says while this write is out; reads say nothing.
    #[must_use]
    pub fn busy(&self) -> Option<&'static str> {
        match self {
            Self::Start { .. } => Some(t!(
                "正在开评测：给每个变体建 worktree、起 agent，可能要几十秒…",
                "Starting the eval: creating a worktree and agent per variant, may take tens of seconds…"
            )),
            Self::Pick { .. } => Some(t!(
                "正在选：合进任务分支、清理其他变体…",
                "Picking: merging into the task branch, cleaning up other variants…"
            )),
            Self::Stop { .. } => Some(t!("正在停…", "Stopping…")),
            _ => None,
        }
    }

    /// Sent with the dry-run call option.
    #[must_use]
    pub fn dry_run(&self) -> bool {
        matches!(self, Self::Estimate { .. })
    }

    /// Writes the person asked for on purpose (they saw the estimate, typed the reason, pressed
    /// stop twice): sent as confirmed so the daemon does not ask again.
    #[must_use]
    pub fn confirmed(&self) -> bool {
        matches!(
            self,
            Self::Start { .. } | Self::Pick { .. } | Self::Stop { .. }
        )
    }
}
