//! The trial tab's state and rules, platform-free: which trial is shown, launching with an
//! estimate, diffs, pick and stop. Every action returns the calls to make ([`Req`]); the view
//! sends them and gives each answer back to [`TrialState::reply`].

use captain_protocol::CaptainError;
use serde_json::Value;

use super::diff::{Compare, Mode};
use super::labels::{best, cost_label, variant_verdict_label};
use super::launch::{Spec, daemon_refusal, refusal, split_variants};
use super::model::{Estimate, Presets, Stats, TrialItem, TrialView, list_items, parse};
use super::race::RunTimes;
use super::req::Req;
use super::waits::Wait;
use crate::{t, tf};

/// A launch waiting on its estimate, then on the person's go.
#[derive(Debug, Clone, PartialEq)]
pub struct Launch {
    pub task: String,
    pub spec: Spec,
    pub estimate: Option<Estimate>,
    /// The person has said go already: it starts as soon as the estimate allows it.
    pub go: bool,
    /// Why it can't run (the daemon said so, or the estimate is over a limit).
    pub refused: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    Info(String),
    Error(String),
}

/// A list read is out; a change meanwhile reads again when it is answered, so the last change
/// of a burst (a worker ending) is never lost.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Listing {
    #[default]
    Idle,
    Out,
    OutDue,
}

/// What `trial.list` has said besides this task's trials.
#[derive(Debug, Default)]
struct Lists {
    /// It has answered for this task: an empty list means there are none.
    read: bool,
    /// Every task's trials, read for a task with subtasks.
    all: Vec<TrialItem>,
}

#[derive(Debug, Default)]
pub struct TrialState {
    pub task: Option<String>,
    pub leaf: bool,
    /// The task's trials, oldest first (ids are uuidv7).
    pub list: Vec<TrialItem>,
    lists: Lists,
    /// The trial the person moved to, when not the newest.
    chosen: Option<String>,
    pub shown: Option<TrialView>,
    /// When the shown trial's workers began, read while it runs.
    pub runs: Vec<RunTimes>,
    pub waits: Vec<Wait>,
    /// A pick or a stop that waits for its 撤销 to run out, then for the daemon. It names its
    /// trial: variant numbers repeat in every trial of a task, so a number alone would be another
    /// trial's work once the tab moves (exploratory P22, 12/22: the wrong variant landed on main).
    held: Option<Req>,
    pub presets: Option<Presets>,
    pub stats: Option<Stats>,
    pub launch: Option<Launch>,
    pub compare: Compare,
    pub notice: Option<Notice>,
    /// The list could not be read.
    pub failed: Option<String>,
    listing: Listing,
    /// A default-preset launch waiting for the presets.
    eval_waits: bool,
    /// A start, pick or stop is out: what to say while the daemon works (a start makes a
    /// worktree per variant and can take a while).
    pub busy: Option<&'static str>,
}

fn not_leaf() -> &'static str {
    t!(
        "只能对叶子任务跑评测：有子任务的任务组合太多（§21.4）",
        "Evals only run on leaf tasks: tasks with subtasks have too many combinations (§21.4)"
    )
}
fn no_presets() -> &'static str {
    t!(
        "没有配置评测预设（config.json 的 trials.presets）",
        "No eval presets configured (trials.presets in config.json)"
    )
}

impl TrialState {
    /// The tab shows `task`; a different task starts fresh.
    pub fn open(&mut self, task: &str, leaf: bool) -> Vec<Req> {
        if self.task.as_deref() != Some(task) {
            *self = Self {
                presets: self.presets.take(),
                stats: self.stats.take(),
                // Leaving the page does not take it back.
                held: self.held.take(),
                task: Some(task.to_owned()),
                ..Self::default()
            };
        }
        self.leaf = leaf;
        let mut out = Vec::new();
        if self.presets.is_none() {
            out.push(Req::Presets);
        }
        out.extend(self.changed());
        out
    }

    /// Something about the task's trials moved (an event).
    pub fn changed(&mut self) -> Vec<Req> {
        if self.leaf {
            self.read_list()
        } else {
            vec![Req::All]
        }
    }

    #[must_use]
    pub fn listed(&self) -> bool {
        self.lists.read
    }

    pub(super) fn all_in(&mut self, items: Vec<TrialItem>) {
        self.lists.all = items;
    }

    /// The state of `task`'s newest trial, if it has any.
    #[must_use]
    pub fn newest_of(&self, task: &str) -> Option<&str> {
        let of = self.lists.all.iter().filter(|t| t.task_id == task);
        of.max_by(|a, b| a.id.cmp(&b.id)).map(|t| t.state.as_str())
    }

    fn read_list(&mut self) -> Vec<Req> {
        let Some(task) = self.task.clone() else {
            return Vec::new();
        };
        if self.listing != Listing::Idle {
            self.listing = Listing::OutDue;
            return Vec::new();
        }
        self.listing = Listing::Out;
        vec![Req::List { task }]
    }

    /// The trial shown: the one moved to, else the newest.
    #[must_use]
    pub fn current(&self) -> Option<&TrialItem> {
        self.chosen
            .as_ref()
            .and_then(|c| self.list.iter().find(|t| &t.id == c))
            .or_else(|| self.list.last())
    }

    /// Moves to the previous or next trial of the task.
    pub fn step(&mut self, next: bool) -> Vec<Req> {
        let at = self
            .current()
            .and_then(|c| self.list.iter().position(|t| t.id == c.id))
            .unwrap_or(0);
        let to = if next {
            (at + 1).min(self.list.len().saturating_sub(1))
        } else {
            at.saturating_sub(1)
        };
        let Some(id) = self.list.get(to).map(|t| t.id.clone()) else {
            return Vec::new();
        };
        self.chosen = Some(id.clone());
        self.compare = Compare::default();
        vec![Req::Show { trial: id }]
    }

    /// Eval with a preset, or the default one.
    pub fn eval(&mut self, preset: Option<String>) -> Vec<Req> {
        if !self.leaf {
            self.notice = Some(Notice::Error(not_leaf().into()));
            return Vec::new();
        }
        let name = preset.or_else(|| self.presets.as_ref().and_then(Presets::default_name));
        match name {
            Some(n) => self.estimate(Spec::Preset(n)),
            None if self.presets.is_none() => {
                self.eval_waits = true;
                vec![Req::Presets]
            }
            None => {
                self.notice = Some(Notice::Error(no_presets().into()));
                Vec::new()
            }
        }
    }

    /// Starts an eval in one press, for a button that names what it may spend: the estimate still
    /// comes first and can stop it. `None` is the default preset.
    pub fn go(&mut self, spec: Option<Spec>) -> Vec<Req> {
        let reqs = match spec {
            Some(spec) if self.leaf => self.estimate(spec),
            _ => self.eval(None),
        };
        if let Some(l) = &mut self.launch {
            l.go = true;
        }
        reqs
    }

    /// None of the versions will do: the task starts the usual way.
    pub fn start_task(&mut self) -> Vec<Req> {
        let task = self.task.clone();
        task.map(|task| Req::Work { task }).into_iter().collect()
    }

    /// Eval with variants typed by hand.
    ///
    /// # Errors
    /// Why the typed list can't run.
    pub fn eval_custom(
        &mut self,
        typed: &str,
        verifier: Option<String>,
        budget: f64,
    ) -> Result<Vec<Req>, String> {
        if !self.leaf {
            return Err(not_leaf().into());
        }
        if budget.is_nan() || budget <= 0.0 {
            return Err(t!("预算要大于 0", "Budget must be above 0").into());
        }
        let variants = split_variants(typed)?;
        Ok(self.estimate(Spec::Custom {
            variants,
            verifier,
            budget,
        }))
    }

    fn estimate(&mut self, spec: Spec) -> Vec<Req> {
        let Some(task) = self.task.clone() else {
            return Vec::new();
        };
        self.launch = Some(Launch {
            task: task.clone(),
            spec: spec.clone(),
            estimate: None,
            go: false,
            refused: None,
        });
        vec![Req::Estimate { task, spec }]
    }

    /// The person saw the estimate and said go.
    pub fn confirm_launch(&mut self) -> Vec<Req> {
        match self.launch.take() {
            Some(l) if l.estimate.is_some() && l.refused.is_none() => vec![Req::Start {
                task: l.task,
                spec: l.spec,
            }],
            other => {
                self.launch = other;
                Vec::new()
            }
        }
    }

    pub fn cancel_launch(&mut self) {
        self.launch = None;
    }

    /// Ticks or unticks a card for comparing. The first variant ticked is set beside the task's
    /// own work when there is any: that is what it would replace.
    pub fn compare(&mut self, variant: u32) -> Vec<Req> {
        let own = self.shown.as_ref().is_some_and(|t| t.baseline.is_some());
        if own && variant != 0 && self.compare.ticks().is_empty() {
            self.compare.tick(0);
        }
        self.compare.tick(variant);
        self.compare_reads()
    }

    pub fn compare_mode(&mut self, mode: Mode) -> Vec<Req> {
        self.compare.set_mode(mode);
        self.compare_reads()
    }

    /// Opens a file in the comparison.
    pub fn compare_file(&mut self, path: &str) -> Vec<Req> {
        self.compare.open(path);
        self.compare_reads()
    }

    /// The reads the comparison on screen still needs.
    pub(super) fn compare_reads(&mut self) -> Vec<Req> {
        let Some(t) = &self.shown else {
            return Vec::new();
        };
        let (trial, task) = (t.trial.clone(), t.task.clone());
        self.compare
            .wants()
            .into_iter()
            .map(|(of, path)| Req::Diff {
                trial: trial.clone(),
                task: task.clone(),
                of,
                path,
            })
            .collect()
    }

    /// Picks a variant of the trial on screen, held until [`Self::let_go`] or its answer. Not while
    /// another trial is being read: the cards still there are not the trial the header names.
    pub fn pick(&mut self, variant: u32) -> Option<Req> {
        let t = self
            .on_screen()
            .filter(|t| self.current().is_none_or(|c| c.id == t.trial))?;
        let v = t.variants.iter().find(|v| v.variant == variant)?;
        if !t.can_pick(v) {
            return None;
        }
        // One press asks for no words, and the daemon wants a reason for the task's log.
        let reason = if best(&t) == Some(variant) {
            t!("验收全过里最便宜的", "Cheapest of those passing acceptance").to_owned()
        } else {
            let (check, cost) = (variant_verdict_label(v).0, cost_label(v).0);
            tf!(
                "在评测页选的：验收 {check}，花费 {cost}",
                "Picked on the eval page: check {check}, cost {cost}"
            )
        };
        self.held = Some(Req::Pick {
            trial: t.trial.clone(),
            variant,
            reason,
        });
        self.held.clone()
    }

    /// Stops the running trial on screen, held like a pick.
    pub fn stop(&mut self) -> Option<Req> {
        let t = self.shown.as_ref().filter(|t| t.state == "running")?;
        self.held = Some(Req::Stop {
            trial: t.trial.clone(),
        });
        self.held.clone()
    }

    /// `req` was taken back, or the daemon has answered it.
    pub fn let_go(&mut self, req: &Req) {
        self.held.take_if(|h| h == req);
    }

    /// `req` is held, and the trial it is about is on screen.
    #[must_use]
    pub fn holds(&self, req: &Req) -> bool {
        let on = self.shown.as_ref().map(|t| &t.trial);
        self.held.as_ref() == Some(req)
            && matches!(req, Req::Pick { trial, .. } | Req::Stop { trial } if on == Some(trial))
    }

    /// The trial on screen is being stopped.
    #[must_use]
    pub fn stopping(&self) -> bool {
        let t = self.shown.as_ref();
        matches!(&self.held, Some(Req::Stop { trial }) if t.is_some_and(|t| t.trial == *trial))
    }

    /// The trial as the page shows it: a held pick counts as picked.
    #[must_use]
    pub fn on_screen(&self) -> Option<TrialView> {
        let mut t = self.shown.clone()?;
        if let Some(Req::Pick { trial, variant, .. }) = &self.held
            && *trial == t.trial
        {
            t.picked_variant = Some(*variant);
        }
        Some(t)
    }

    /// The daemon's answer to `req`.
    pub fn reply(&mut self, req: &Req, result: Result<Value, CaptainError>) -> Vec<Req> {
        super::reply::apply(self, req, result)
    }

    pub(super) fn set_list(&mut self, task: &str, mut items: Vec<TrialItem>) -> Vec<Req> {
        if self.task.as_deref() != Some(task) {
            return Vec::new();
        }
        let due = self.listing == Listing::OutDue;
        self.listing = Listing::Idle;
        self.lists.read = true;
        self.failed = None;
        items.sort_by(|a, b| a.id.cmp(&b.id));
        self.list = items;
        let mut out: Vec<Req> = self
            .current()
            .map(|t| Req::Show {
                trial: t.id.clone(),
            })
            .into_iter()
            .collect();
        if due {
            out.extend(self.read_list());
        }
        out
    }

    pub(super) fn list_failed(&mut self, why: String) {
        self.listing = Listing::Idle;
        self.failed = Some(why);
    }

    pub(super) fn presets_in(&mut self, p: Option<Presets>) -> Vec<Req> {
        if p.is_some() {
            self.presets = p;
        }
        if !std::mem::take(&mut self.eval_waits) {
            return Vec::new();
        }
        if self
            .presets
            .as_ref()
            .and_then(Presets::default_name)
            .is_some()
        {
            return self.eval(None);
        }
        self.notice = Some(Notice::Error(no_presets().into()));
        Vec::new()
    }

    pub(super) fn estimated(&mut self, result: Result<Value, CaptainError>) -> Vec<Req> {
        let Some(l) = &self.launch else {
            return Vec::new();
        };
        let (estimate, refused) = match result {
            Ok(v) => {
                let e = v.get("estimate").and_then(|e| parse::<Estimate>(e).ok());
                let r = e
                    .as_ref()
                    .and_then(|e| refusal(&l.spec, self.presets.as_ref(), e));
                (e, r)
            }
            Err(e) => (None, Some(daemon_refusal(&e))),
        };
        let Some(l) = &mut self.launch else {
            return Vec::new();
        };
        l.estimate = estimate;
        l.refused = refused;
        // Refused, it stays on screen with the reason.
        if std::mem::take(&mut l.go) {
            self.confirm_launch()
        } else {
            Vec::new()
        }
    }

    /// A new trial is the newest: show it, not the one moved to before.
    pub(super) fn started(&mut self) -> Vec<Req> {
        self.chosen = None;
        self.after_write()
    }

    pub(super) fn after_write(&mut self) -> Vec<Req> {
        self.compare = Compare::default();
        let mut out = vec![Req::Presets];
        out.extend(self.read_list());
        out
    }

    /// A shown trial that changed at all may have moved the 24-hour total: a variant's cost, or a
    /// verifier's run, can land without the trial's own state or spend moving (Mac mini 12/21:
    /// the header kept the old allowance after the verdicts came in). Read it again.
    pub(super) fn shown_in(&mut self, t: TrialView) -> Vec<Req> {
        if self.current().is_none_or(|c| c.id != t.trial) {
            return Vec::new();
        }
        let moved = self
            .shown
            .as_ref()
            .is_some_and(|old| old.trial == t.trial && *old != t);
        let ended = self
            .shown
            .as_ref()
            .is_some_and(|old| old.trial == t.trial && old.state == "running")
            && t.state != "running";
        // "Eval started…" is stale once it has ended (Mac mini 12/21); errors stay.
        if ended && matches!(self.notice, Some(Notice::Info(_))) {
            self.notice = None;
        }
        // Variant numbers repeat in every trial: what was read for another one is not this one's.
        if self.shown.as_ref().is_some_and(|old| old.trial != t.trial) {
            self.compare = Compare::default();
        }
        let first = self.shown.as_ref().is_none_or(|old| old.trial != t.trial);
        let mut out = Vec::new();
        if moved {
            out.push(Req::Presets);
        }
        if first || moved {
            out.push(Req::Asks {
                task: t.task.clone(),
            });
        }
        // #0's cost is in the task's runs.
        let own = t.baseline.is_some() && (first || moved);
        if own || (t.state == "running" && self.starts_missing(&t)) {
            out.push(Req::Runs {
                task: t.task.clone(),
            });
        }
        self.shown = Some(t);
        out
    }

    /// A version is at work and when it began is not known yet.
    fn starts_missing(&self, t: &TrialView) -> bool {
        t.variants
            .iter()
            .filter(|v| v.duration_sec.is_none())
            .any(|v| {
                v.run.as_ref().is_some_and(|r| {
                    !self
                        .runs
                        .iter()
                        .any(|x| x.id == *r && x.started_at.is_some())
                })
            })
    }

    /// The picked variant shows as picked at once, before the list is read again.
    pub(super) fn picked(&mut self, trial: &str, variant: u32, reason: &str) {
        if let Some(t) = self.shown.as_mut().filter(|t| t.trial == trial) {
            t.picked_variant = Some(variant);
            t.pick_reason = Some(reason.to_owned());
        }
    }

    pub(super) fn list_of(v: &Value) -> Vec<TrialItem> {
        list_items(v)
    }
}
