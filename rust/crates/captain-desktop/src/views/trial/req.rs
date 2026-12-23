//! The daemon calls the trial tab makes, as data: the view sends them through the app's store and
//! hands each answer back with the request it answers, so the tab's logic tests without a daemon.

use serde_json::{Value, json};

use super::diff::Of;
use super::launch::Spec;
use crate::t;

#[derive(Debug, Clone, PartialEq)]
pub enum Req {
    List {
        task: String,
    },
    /// Every task's evals, for the page that chooses one.
    All,
    Show {
        trial: String,
    },
    /// The task's runs, for when each version's worker began.
    Runs {
        task: String,
    },
    /// The task's questions, for how long each version waited for its answers.
    Asks {
        task: String,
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
    /// What `of` compares: the changed files, or with `path` that file's patch (the daemon gives
    /// whole patches only per path).
    Diff {
        trial: String,
        task: String,
        of: Of,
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
    /// None of the versions will do: a worker does the task as if there had been no eval.
    Work {
        task: String,
    },
}

impl Req {
    #[must_use]
    pub fn method(&self) -> &'static str {
        match self {
            Self::List { .. } | Self::All => "trial.list",
            Self::Show { .. } => "trial.show",
            Self::Runs { .. } => "run.list",
            Self::Asks { .. } => "ask.list",
            Self::Presets => "trial.presets",
            Self::Stats => "trial.stats",
            Self::Estimate { .. } | Self::Start { .. } => "trial.start",
            Self::Diff { of: Of::Own, .. } => "code.diff",
            Self::Diff { .. } => "trial.diff",
            Self::Pick { .. } => "trial.pick",
            Self::Stop { .. } => "trial.stop",
            Self::Work { .. } => "run.start",
        }
    }

    #[must_use]
    pub fn params(&self) -> Value {
        match self {
            Self::List { task } | Self::Work { task } => json!({"taskId": task}),
            Self::Show { trial } | Self::Stop { trial } => json!({"trialId": trial}),
            Self::Runs { task } | Self::Asks { task } => json!({"taskId": task, "limit": 500}),
            Self::All | Self::Presets | Self::Stats => json!({}),
            Self::Estimate { task, spec } | Self::Start { task, spec } => spec.params(task),
            Self::Diff {
                trial,
                task,
                of,
                path,
            } => {
                let mut p = match of {
                    Of::Own => json!({"taskId": task}),
                    Of::Variant(a) => json!({"trialId": trial, "a": a}),
                    // The task's own work is asked for by flag: it has no number there.
                    Of::Between(0, a) => json!({"trialId": trial, "a": a, "original": true}),
                    Of::Between(a, b) => json!({"trialId": trial, "a": a, "b": b}),
                };
                if let (Some(o), Some(path)) = (p.as_object_mut(), path) {
                    o.insert("path".into(), json!(path));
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
                "正在开评测：给每个变体准备文件夹、起 agent，可能要几十秒…",
                "Starting the eval: creating a worktree and agent per variant, may take tens of seconds…"
            )),
            Self::Pick { .. } => Some(t!(
                "正在选：合进任务分支、清理其他变体…",
                "Picking: merging into the task branch, cleaning up other variants…"
            )),
            Self::Stop { .. } => Some(t!("正在停…", "Stopping…")),
            Self::Work { .. } => Some(t!("正在开工…", "Starting the task…")),
            _ => None,
        }
    }

    /// Sent with the dry-run call option.
    #[must_use]
    pub fn dry_run(&self) -> bool {
        matches!(self, Self::Estimate { .. })
    }

    /// Writes the person asked for on purpose (they saw the estimate, or pressed
    /// the button for it): sent as confirmed so the daemon does not ask again.
    #[must_use]
    pub fn confirmed(&self) -> bool {
        matches!(
            self,
            Self::Start { .. } | Self::Pick { .. } | Self::Stop { .. }
        )
    }
}
