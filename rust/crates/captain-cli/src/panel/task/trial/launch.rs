//! Launching a trial: presets, typed variants, the dry-run estimate and its refusals.

use super::{
    Custom, Cx, Effect, Estimate, Instant, KeyCode, KeyEvent, Launch, MAX_VARIANTS, Presets, Spec,
    TrialTab, leaf, usd,
};

impl TrialTab {
    /// Runs a command another tab sent: the tree menu's Eval items.
    pub(super) fn eval(&mut self, cmd: &str, cx: &Cx<'_>) -> Effect {
        if !leaf(cx) {
            return Effect::error(vec![
                "只能对叶子任务跑试验：有子任务的任务组合太多（§21.4）".into(),
            ]);
        }
        match cmd {
            "presets" => {
                self.chooser = Some(0);
                if self.presets.is_none() {
                    return self.fetch_presets(Instant::now());
                }
                Effect::None
            }
            "custom" => self.ask_variants(),
            _ => {
                let name = cmd
                    .strip_prefix("eval:")
                    .map(str::to_owned)
                    .or_else(|| self.presets.as_ref().and_then(Presets::default_name));
                match name {
                    Some(n) => self.start(cx.sel, Spec::Preset(n)),
                    None if self.presets.is_none() => {
                        // Presets not read yet: read them, then launch the default.
                        self.launch = Some(Launch {
                            task: cx.sel.to_owned(),
                            spec: Spec::Preset(String::new()),
                            estimate: None,
                            refused: None,
                        });
                        self.fetch_presets(Instant::now())
                    }
                    None => Effect::error(vec![
                        "没有配置试验预设（config.json 的 trials.presets）".into(),
                    ]),
                }
            }
        }
    }

    pub(super) fn ask_variants(&mut self) -> Effect {
        let initial = self
            .presets
            .as_ref()
            .and_then(|p| p.default_name().and_then(|n| p.presets.get(&n).cloned()))
            .map(|p| p.variants.join(","))
            .unwrap_or_default();
        self.custom = Some(Custom::default());
        Effect::Prompt {
            label: format!("变体（模型:effort，逗号隔开，最多 {MAX_VARIANTS} 个）"),
            tag: "variants".into(),
            initial,
        }
    }

    /// Asks the daemon for the estimate; ⏎ on the card then starts it.
    pub(super) fn start(&mut self, task: &str, spec: Spec) -> Effect {
        let params = spec.params(task);
        self.launch = Some(Launch {
            task: task.to_owned(),
            spec,
            estimate: None,
            refused: None,
        });
        // A dry run of trial.start is the estimate (§21.3 `--dry-run`): no worktree, no spend.
        Effect::Preview {
            tag: "estimate".into(),
            method: "trial.start",
            params,
        }
    }

    /// The budget a launch would spend: the one typed, else its preset's.
    pub(super) fn budget_of(&self, spec: &Spec) -> Option<f64> {
        match spec {
            Spec::Custom { budget, .. } => Some(*budget),
            Spec::Preset(n) => self
                .presets
                .as_ref()
                .and_then(|p| p.presets.get(n))
                .and_then(|p| p.budget_usd),
        }
    }

    /// Why a launch with this estimate must not run, if it must not (§21.3: over the preset's
    /// budget or today's remaining allowance).
    pub(super) fn refusal(&self, spec: &Spec, e: &Estimate) -> Option<String> {
        let budget = self.budget_of(spec);
        if let (Some(b), Some(total)) = (budget, e.total_usd)
            && total > b
        {
            return Some(format!(
                "预估 {} 超过预算 {}，不跑",
                usd(total, true),
                usd(b, false)
            ));
        }
        let remaining = self.presets.as_ref().and_then(|p| p.remaining_usd)?;
        // The budget is what the trial may spend: that much has to be left.
        let need = budget.or(e.total_usd)?;
        (need > remaining).then(|| {
            format!(
                "24 小时内的实验额度只剩 {}，这次要 {}，不跑",
                usd(remaining, false),
                usd(need, false)
            )
        })
    }

    pub(super) fn launch_key(&mut self, k: &KeyEvent) -> Effect {
        let Some(l) = &self.launch else {
            return Effect::None;
        };
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.launch = None;
                Effect::None
            }
            KeyCode::Enter if l.estimate.is_some() && l.refused.is_none() => {
                let params = l.spec.params(&l.task);
                self.launch = None;
                Effect::Call {
                    label: "开始试验".into(),
                    method: "trial.start",
                    params,
                    confirmed: true,
                    then: Some("started".into()),
                }
            }
            _ => Effect::None,
        }
    }

    /// The default preset first, so ⏎ right away runs it; the others; then variants typed by hand.
    pub(super) fn chooser_rows(&self) -> Vec<String> {
        let default = self.presets.as_ref().and_then(Presets::default_name);
        let mut rows: Vec<String> = default.iter().cloned().collect();
        rows.extend(
            self.presets
                .iter()
                .flat_map(|p| p.presets.keys())
                .filter(|k| Some(*k) != default.as_ref())
                .cloned(),
        );
        rows.push("自定义…".into());
        rows
    }

    pub(super) fn chooser_key(&mut self, k: &KeyEvent, cx: &Cx<'_>) -> Effect {
        let rows = self.chooser_rows();
        let Some(i) = self.chooser else {
            return Effect::None;
        };
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.chooser = Some(i.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => {
                self.chooser = Some((i + 1).min(rows.len().saturating_sub(1)));
            }
            KeyCode::Esc | KeyCode::Char('q') => self.chooser = None,
            KeyCode::Enter => {
                self.chooser = None;
                if i + 1 >= rows.len() {
                    return self.ask_variants();
                }
                if let Some(name) = rows.get(i) {
                    return self.start(cx.sel, Spec::Preset(name.clone()));
                }
            }
            _ => {}
        }
        Effect::None
    }
}
