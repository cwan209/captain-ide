//! The trial tab's state and rules, platform-free: which trial is shown, launching with an
//! estimate, diffs, pick and stop. Every action returns the calls to make ([`Req`]); the view
//! sends them and gives each answer back to [`TrialState::reply`].

use captain_protocol::CaptainError;
use serde_json::Value;

use super::diff::DiffView;
use super::labels::{best, model_effort};
use super::launch::{Spec, daemon_refusal, refusal, split_variants};
use super::model::{Estimate, Presets, Stats, TrialItem, TrialView, list_items, parse};
use super::req::Req;
use crate::{t, tf};

/// A launch waiting on its estimate, then on the person's go.
#[derive(Debug, Clone, PartialEq)]
pub struct Launch {
    pub task: String,
    pub spec: Spec,
    pub estimate: Option<Estimate>,
    /// Why it can't run (the daemon said so, or the estimate is over a limit).
    pub refused: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    Info(String),
    Error(String),
}

/// The pick box is open: which variant, of which trial. Variant numbers repeat in every trial of
/// a task, so the number alone would name another trial's work once the tab moves (exploratory
/// P22, 12/22: the wrong variant landed on main).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picking {
    pub trial: String,
    pub variant: u32,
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

#[derive(Debug, Default)]
pub struct TrialState {
    pub task: Option<String>,
    pub leaf: bool,
    /// The task's trials, oldest first (ids are uuidv7).
    pub list: Vec<TrialItem>,
    /// The trial the person moved to, when not the newest.
    chosen: Option<String>,
    pub shown: Option<TrialView>,
    /// The variant whose pick reason is being typed.
    pub picking: Option<Picking>,
    pub presets: Option<Presets>,
    pub stats: Option<Stats>,
    pub launch: Option<Launch>,
    pub diff: Option<DiffView>,
    stop_armed: bool,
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
                task: Some(task.to_owned()),
                ..Self::default()
            };
        }
        self.leaf = leaf;
        let mut out = Vec::new();
        if self.presets.is_none() {
            out.push(Req::Presets);
        }
        if leaf {
            out.extend(self.read_list());
        }
        out
    }

    /// Something about the task's trials moved (an event).
    pub fn changed(&mut self) -> Vec<Req> {
        if self.leaf {
            self.read_list()
        } else {
            Vec::new()
        }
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
        self.diff = None;
        self.picking = None;
        self.stop_armed = false;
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

    /// One variant against its base.
    pub fn diff_base(&mut self, variant: u32) -> Vec<Req> {
        self.open_diff(variant, None)
    }

    /// The variants ticked for comparing: the open diff's one or two sides.
    #[must_use]
    pub fn compared(&self) -> Vec<u32> {
        self.diff
            .as_ref()
            .map(|d| std::iter::once(d.a).chain(d.b).collect())
            .unwrap_or_default()
    }

    /// Ticks or unticks a card for comparing: one variant ticked diffs it against its base, two
    /// diff each other, a variant with #0 (the task's own work) diffs it against that work; a
    /// third tick replaces the older of the two. #0 alone has nothing to diff yet.
    pub fn compare(&mut self, variant: u32) -> Vec<Req> {
        let mut set = self.compared();
        if let Some(at) = set.iter().position(|v| *v == variant) {
            set.remove(at);
        } else {
            if set.len() == 2 {
                set.remove(0);
            }
            set.push(variant);
        }
        match set.as_slice() {
            [0] => {
                self.diff = Some(DiffView {
                    a: 0,
                    ..DiffView::default()
                });
                Vec::new()
            }
            [a] => self.open_diff(*a, None),
            [0, b] | [b, 0] => self.open_diff(*b, Some(0)),
            [a, b] => self.open_diff(*a, Some(*b)),
            _ => {
                self.diff = None;
                Vec::new()
            }
        }
    }

    fn open_diff(&mut self, a: u32, b: Option<u32>) -> Vec<Req> {
        let Some(t) = &self.shown else {
            return Vec::new();
        };
        let trial = t.trial.clone();
        self.diff = Some(DiffView {
            title: DiffView::title(a, b),
            a,
            b,
            pending: 1,
            ..DiffView::default()
        });
        vec![Req::Diff {
            trial,
            a,
            b,
            path: None,
        }]
    }

    pub fn close_diff(&mut self) {
        self.diff = None;
    }

    /// The reason the pick box starts with: the suggestion's, else empty.
    #[must_use]
    pub fn suggested_reason(&self, variant: u32) -> String {
        match &self.shown {
            Some(t) if best(t) == Some(variant) => {
                t!("验收全过里最便宜的", "Cheapest of those passing acceptance").into()
            }
            _ => String::new(),
        }
    }

    /// Opens the pick box on a variant of the trial on screen. Not while another trial is being
    /// read: the cards still there are not the trial the header names.
    pub fn start_pick(&mut self, variant: u32) -> bool {
        self.picking = self
            .shown
            .as_ref()
            .filter(|t| self.current().is_none_or(|c| c.id == t.trial))
            .map(|t| Picking {
                trial: t.trial.clone(),
                variant,
            });
        self.picking.is_some()
    }

    /// The pick the open box asks for.
    ///
    /// # Errors
    /// Why it can't be picked now.
    pub fn pick(&self, reason: &str) -> Result<Req, String> {
        let (t, variant) = self
            .shown
            .as_ref()
            .zip(self.picking.as_ref())
            .filter(|(t, p)| t.trial == p.trial)
            .map(|(t, p)| (t, p.variant))
            .ok_or(t!(
                "先点一个变体的「选这个」",
                "Press Pick this on a variant first"
            ))?;
        if t.state == "running" {
            return Err(t!(
                "还有变体在跑：跑完（或停掉）再选",
                "Variants are still running: pick after they finish (or stop them)"
            )
            .into());
        }
        let v = t
            .variants
            .iter()
            .find(|v| v.variant == variant)
            .ok_or(t!("没有这个变体", "No such variant"))?;
        if reason.trim().is_empty() {
            return Err(tf!(
                "选 #{}（{}）要写理由（进事件表和任务日志）",
                "Picking #{} ({}) needs a reason (goes to the event log and task log)",
                variant,
                model_effort(v)
            ));
        }
        Ok(Req::Pick {
            trial: t.trial.clone(),
            variant,
            reason: reason.trim().to_owned(),
        })
    }

    /// Stop takes two presses: the first arms it and says what it costs.
    pub fn stop(&mut self) -> Vec<Req> {
        let Some(t) = self.shown.as_ref().filter(|t| t.state == "running") else {
            return Vec::new();
        };
        if self.stop_armed {
            self.stop_armed = false;
            return vec![Req::Stop {
                trial: t.trial.clone(),
            }];
        }
        self.stop_armed = true;
        self.notice = Some(Notice::Error(
            t!("停掉还在跑的变体（已花的钱不退）。再按一次确认", "Stop the variants still running (money spent is not refunded). Press again to confirm").into(),
        ));
        Vec::new()
    }

    /// Any other action disarms a pending stop.
    pub fn disarm(&mut self) {
        self.stop_armed = false;
    }

    #[must_use]
    pub fn stop_armed(&self) -> bool {
        self.stop_armed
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

    pub(super) fn estimated(&mut self, result: Result<Value, CaptainError>) {
        let Some(l) = &self.launch else {
            return;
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
        if let Some(l) = &mut self.launch {
            l.estimate = estimate;
            l.refused = refused;
        }
    }

    /// A new trial is the newest: show it, not the one moved to before.
    pub(super) fn started(&mut self) -> Vec<Req> {
        self.chosen = None;
        self.after_write()
    }

    pub(super) fn after_write(&mut self) -> Vec<Req> {
        self.diff = None;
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
        if self.picking.as_ref().is_some_and(|p| p.trial != t.trial) {
            self.picking = None;
        }
        self.shown = Some(t);
        if moved {
            vec![Req::Presets]
        } else {
            Vec::new()
        }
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
