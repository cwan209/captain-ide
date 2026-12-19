//! Acting on the variants: diffs (whole or file by file), pick, stop, other trials, answers.

use super::{
    BTreeMap, CaptainError, Cx, DIFF_FILES, Deserialize, Effect, Estimate, KeyCode, KeyEvent,
    Parts, TrialItem, TrialTab, TrialView, Value, Variant, View, best, daemon_refusal, json,
    model_effort, parse, short,
};

impl TrialTab {
    pub(super) fn diff(&mut self, t: &TrialView, a: u32, b: Option<u32>) -> Effect {
        let mut params = json!({"trialId": t.trial, "a": a});
        if let (Some(b), Some(o)) = (b, params.as_object_mut()) {
            o.insert("b".into(), json!(b));
        }
        self.parts = None;
        self.diff_params = params.clone();
        Effect::Fetch {
            tag: b.map_or_else(|| format!("diff:#{a}"), |b| format!("diff:#{a} ↔ #{b}")),
            method: "trial.diff",
            params,
        }
    }

    /// A trial.diff answer: the patch when it came whole, else one read per file.
    pub(super) fn diff_answer(&mut self, which: &str, v: &Value) -> Effect {
        let title = format!("diff {which}");
        let cut = v.get("truncated").and_then(Value::as_bool) == Some(true);
        if let Some(patch) = v.get("patch").and_then(Value::as_str) {
            return Effect::Overlay {
                title: format!("{title}{}", if cut { " · 太长，已截断" } else { "" }),
                lines: patch.lines().map(str::to_owned).collect(),
                diff: true,
            };
        }
        let files: Vec<&Value> = v
            .get("files")
            .and_then(Value::as_array)
            .map(|a| a.iter().collect())
            .unwrap_or_default();
        if files.is_empty() {
            return Effect::Overlay {
                title,
                lines: vec!["（没有改动）".into()],
                diff: false,
            };
        }
        let path = |f: &Value| {
            f.get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        };
        let head: Vec<String> = files
            .iter()
            .map(|f| {
                let n = |k: &str| f.get(k).and_then(Value::as_u64).unwrap_or(0);
                format!("{}  +{} −{}", path(f), n("additions"), n("deletions"))
            })
            .collect();
        let base = self.diff_params.clone();
        let fetches: Vec<Effect> = files
            .iter()
            .take(DIFF_FILES)
            .enumerate()
            .map(|(i, f)| {
                let mut q = base.clone();
                if let Some(o) = q.as_object_mut() {
                    o.insert("path".into(), json!(path(f)));
                }
                Effect::Fetch {
                    tag: format!("part:{i}"),
                    method: "trial.diff",
                    params: q,
                }
            })
            .collect();
        self.parts = Some(Parts {
            title,
            head,
            want: fetches.len(),
            got: BTreeMap::new(),
        });
        Effect::Many(fetches)
    }

    pub(super) fn part_answer(&mut self, i: usize, result: Result<Value, CaptainError>) -> Effect {
        let Some(p) = &mut self.parts else {
            return Effect::None;
        };
        let lines = match result {
            Ok(v) => v.get("patch").and_then(Value::as_str).map_or_else(
                || vec!["（二进制文件）".to_owned()],
                |t| t.lines().map(str::to_owned).collect(),
            ),
            Err(e) => vec![format!("（读不了：{}）", e.body.message)],
        };
        p.got.insert(i, lines);
        if p.got.len() < p.want {
            return Effect::None;
        }
        let Some(p) = self.parts.take() else {
            return Effect::None;
        };
        let mut lines = p.head;
        lines.push(String::new());
        for part in p.got.into_values() {
            lines.extend(part);
        }
        Effect::Overlay {
            title: p.title,
            lines,
            diff: true,
        }
    }

    pub(super) fn pick(&self, t: &TrialView, v: &Variant) -> Effect {
        if t.state == "running" {
            return Effect::error(vec!["还有变体在跑：跑完（或 s 停掉）再选".into()]);
        }
        let _ = self;
        let initial = if best(t) == Some(v.variant) {
            "验收全过里最便宜的".to_owned()
        } else {
            String::new()
        };
        Effect::Prompt {
            label: format!("选 #{}（{}）的理由", v.variant, model_effort(v)),
            tag: format!("pick:{}:{}", t.trial, v.variant),
            initial,
        }
    }

    /// `[` / `]`: the task's previous or next trial.
    pub(super) fn other_trial(&mut self, cx: &Cx<'_>, next: bool) -> Effect {
        let Some(list) = self.lists.get(cx.sel) else {
            return Effect::None;
        };
        let cur = self
            .current(cx.sel)
            .and_then(|c| list.iter().position(|x| x.id == c.id))
            .unwrap_or(0);
        let to = if next {
            (cur + 1).min(list.len().saturating_sub(1))
        } else {
            cur.saturating_sub(1)
        };
        let Some(id) = list.get(to).map(|x| x.id.clone()) else {
            return Effect::None;
        };
        self.chosen.insert(cx.sel.to_owned(), id.clone());
        self.cursor = 0;
        self.marked = None;
        Self::fetch_show(&id)
    }

    /// Keys that act on the variant under the cursor.
    pub(super) fn variant_key(
        &mut self,
        key: &KeyEvent,
        cx: &Cx<'_>,
        armed: Option<&str>,
    ) -> Effect {
        let Some(trial) = self.view_of(cx.sel).cloned() else {
            return Effect::None;
        };
        let at = self.cursor.min(trial.variants.len().saturating_sub(1));
        let Some(var) = trial.variants.get(at).cloned() else {
            return Effect::None;
        };
        match key.code {
            KeyCode::Enter => self.diff(&trial, var.variant, None),
            KeyCode::Char('v') => match self.marked {
                Some(m) if m == var.variant => {
                    self.marked = None;
                    Effect::None
                }
                Some(m) => {
                    self.marked = None;
                    self.diff(&trial, m, Some(var.variant))
                }
                None => {
                    self.marked = Some(var.variant);
                    Effect::info(format!(
                        "已标记 #{}：移到另一个变体再按 v 看两者的 diff",
                        var.variant
                    ))
                }
            },
            KeyCode::Char('*') => self.pick(&trial, &var),
            KeyCode::Char('s') if trial.state == "running" => {
                if armed == Some(trial.trial.as_str()) {
                    return Effect::Call {
                        label: format!("停止试验 {}", short(&trial.trial)),
                        method: "trial.stop",
                        params: json!({"trialId": trial.trial}),
                        confirmed: true,
                        then: Some("stopped".into()),
                    };
                }
                self.stop_armed = Some(trial.trial.clone());
                Effect::error(vec![
                    "停掉还在跑的变体（已花的钱不退）。再按 s 确认，别的键取消".into(),
                ])
            }
            _ => Effect::None,
        }
    }

    /// Answers to a launch, a stop or a pick.
    pub(super) fn answered(
        &mut self,
        tag: &str,
        result: Result<Value, CaptainError>,
        cx: &Cx<'_>,
    ) -> Effect {
        if tag == "estimate" {
            #[derive(Deserialize)]
            struct Answer {
                estimate: Estimate,
            }
            let refusal = match &result {
                Ok(_) => None,
                Err(e) => Some(daemon_refusal(e)),
            };
            let est = result.and_then(parse::<Answer>).ok().map(|a| a.estimate);
            let refused = match (&est, &self.launch) {
                (Some(e), Some(l)) => self.refusal(&l.spec, e),
                _ => refusal,
            };
            if let Some(l) = &mut self.launch {
                l.estimate = est;
                l.refused = refused;
            }
            return Effect::None;
        }
        if tag == "started" {
            #[derive(Deserialize, Default)]
            #[serde(default)]
            struct Started {
                trial: Option<TrialItem>,
                ask: Option<Value>,
            }
            return match result {
                Ok(v) => {
                    let s: Started = serde_json::from_value(v).unwrap_or_default();
                    self.asked.remove(cx.sel);
                    self.presets_asked = None;
                    let mut out = vec![self.changed(cx)];
                    if let Some(t) = s.trial {
                        self.chosen.remove(cx.sel);
                        self.cursor = 0;
                        out.push(Effect::info(format!(
                            "试验 {} 开始了：每个变体一个 worktree，跑完在这里比较",
                            short(&t.id)
                        )));
                    } else if s.ask.is_some() {
                        out.push(Effect::info(
                            "超过 agent 的预算上限：已经发了一个 ask 等你批",
                        ));
                    }
                    Effect::Many(out)
                }
                Err(e) => Effect::error(vec![daemon_refusal(&e)]),
            };
        }
        if tag == "stopped" || tag == "picked" {
            return match result {
                Ok(v) => {
                    self.asked.remove(cx.sel);
                    let msg = if tag == "stopped" {
                        "试验停了".to_owned()
                    } else {
                        let branch = v.get("branch").and_then(Value::as_str).unwrap_or("");
                        format!("选好了：任务现在用 {branch}，其他变体的 worktree 已清理")
                    };
                    Effect::Many(vec![self.changed(cx), Effect::info(msg)])
                }
                Err(e) => Effect::error(vec![e.body.message]),
            };
        }
        Effect::None
    }
}
