//! Drawing the tab: the launch card, the preset chooser, and the variants side by side.

use super::{
    Block, Borders, Clear, Color, Cx, Frame, Launch, Line, Modifier, Paragraph, Presets, Rect,
    Span, Spec, Style, TrialTab, TrialView, UnicodeWidthStr, Variant, Wrap, best, diff_label, dim,
    duration, fit, model_effort, outcome_label, short, state_label, usd, verdict_label,
};

impl TrialTab {
    pub(super) fn draw_launch(&self, f: &mut Frame<'_>, area: Rect, l: &Launch, cx: &Cx<'_>) {
        let title = cx.data.node(&l.task).map_or("", |n| n.title.as_str());
        let mut lines: Vec<Line<'static>> = Vec::new();
        let (what, variants, verifier) = match &l.spec {
            Spec::Preset(n) => {
                let p = self.presets.as_ref().and_then(|p| p.presets.get(n));
                (
                    format!("预设 {n}"),
                    p.map(|p| p.variants.join("  ")).unwrap_or_default(),
                    p.and_then(|p| p.verifier.clone()),
                )
            }
            Spec::Custom {
                variants, verifier, ..
            } => ("自定义".into(), variants.join("  "), verifier.clone()),
        };
        lines.push(Line::styled(
            fit(&format!("Eval「{title}」· {what}"), area.width as usize),
            Style::default().add_modifier(Modifier::BOLD),
        ));
        if !variants.is_empty() {
            lines.push(Line::raw(format!("变体  {variants}")));
        }
        lines.push(Line::raw(format!(
            "验收  {}（每个变体同一个 verifier）",
            verifier.unwrap_or_else(|| "默认".into())
        )));
        if let Some(b) = self.budget_of(&l.spec) {
            lines.push(Line::raw(format!("预算  {}", usd(b, false))));
        }
        match &l.estimate {
            None if l.refused.is_none() => lines.push(Line::styled("预估中…", dim())),
            None => {}
            Some(e) => match e.total_usd {
                Some(total) if e.basis == "history" => {
                    let each: Vec<String> = e
                        .per_variant_usd
                        .iter()
                        .map(|x| x.map_or_else(|| "?".into(), cents))
                        .collect();
                    lines.push(Line::raw(format!(
                        "预估  {}（各变体 {}，按历史 {} 次同尺寸任务）",
                        cents(total),
                        each.join(" / "),
                        e.samples
                    )));
                }
                _ => lines.push(Line::raw("预估  没有历史数据，估不了：最多花到预算为止")),
            },
        }
        if let Some(p) = &self.presets
            && let Some(r) = p.remaining_usd
        {
            lines.push(Line::styled(
                format!(
                    "最近 24 小时已花 {}，还剩 {}",
                    usd(p.spent_today_usd.unwrap_or(0.0), false),
                    usd(r, false)
                ),
                dim(),
            ));
        }
        lines.push(Line::raw(""));
        if let Some(r) = &l.refused {
            lines.push(Line::styled(r.clone(), Style::default().fg(Color::Red)));
            lines.push(Line::styled("Esc 关", dim()));
        } else if l.estimate.is_some() {
            lines.push(Line::styled(
                "⏎ 开始  Esc 取消",
                Style::default().fg(Color::Cyan),
            ));
        }
        let h = u16::try_from(lines.len() + 2)
            .unwrap_or(area.height)
            .min(area.height);
        let r = Rect::new(area.x, area.y, area.width, h);
        f.render_widget(Clear, r);
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .block(Block::default().borders(Borders::ALL).title(" 发起试验 ")),
            r,
        );
    }

    pub(super) fn draw_chooser(&self, f: &mut Frame<'_>, area: Rect, sel: usize) {
        let rows = self.chooser_rows();
        let default = self.presets.as_ref().and_then(Presets::default_name);
        let lines: Vec<Line<'static>> = rows
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let p = self.presets.as_ref().and_then(|p| p.presets.get(name));
                let mut text = name.clone();
                if default.as_deref() == Some(name.as_str()) {
                    text.push_str("（默认）");
                }
                if let Some(p) = p {
                    text.push_str("  ");
                    text.push_str(&p.variants.join(" "));
                    if let Some(b) = p.budget_usd {
                        text.push_str("  ");
                        text.push_str(&usd(b, false));
                    }
                }
                let style = if i == sel {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default()
                };
                Line::styled(format!(" {} ", fit(&text, area.width as usize)), style)
            })
            .collect();
        let h = u16::try_from(lines.len() + 2)
            .unwrap_or(area.height)
            .min(area.height);
        let r = Rect::new(area.x, area.y, area.width, h);
        f.render_widget(Clear, r);
        f.render_widget(
            Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" 选预设 ")),
            r,
        );
    }

    pub(super) fn draw_trial(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        cx: &Cx<'_>,
        trial: &TrialView,
    ) {
        let mut top = self.draw_head(frame, area, cx, trial);
        top += 1;
        let rows = Rect::new(area.x, top, area.width, area.bottom().saturating_sub(top));
        top += self.draw_rows(frame, rows, trial);
        let cur = self.cursor.min(trial.variants.len().saturating_sub(1));
        if let Some(var) = trial.variants.get(cur)
            && top + 1 < area.bottom()
        {
            top += 1;
            draw_detail(
                frame,
                Rect::new(area.x, top, area.width, area.bottom() - top),
                trial,
                var,
            );
        }
    }

    /// The trial's state, spend and verifier, and its pick. Returns the row below it.
    pub(super) fn draw_head(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        cx: &Cx<'_>,
        trial: &TrialView,
    ) -> u16 {
        let count = self.lists.get(cx.sel).map_or(0, Vec::len);
        let at = self
            .lists
            .get(cx.sel)
            .and_then(|l| l.iter().position(|x| x.id == trial.trial))
            .map_or(0, |i| i + 1);
        let verifier = if trial.verifier.is_empty() {
            "—"
        } else {
            &trial.verifier
        };
        let mut head = vec![
            Span::styled(
                format!("{} · {}", short(&trial.trial), state_label(&trial.state)),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw(format!(
                " · 花了 {} / 预算 {}（每个变体上限 {}）· 验收 {verifier}",
                usd(trial.spent_usd, false),
                usd(trial.budget_usd, false),
                usd(variant_cap(trial), false),
            )),
        ];
        // Claude checks a variant's cap when a turn ends, so a turn can run past it (§21.4).
        if trial
            .variants
            .iter()
            .any(|v| v.cost_usd.is_some_and(|c| c > variant_cap(trial) + 0.005))
        {
            head.push(Span::styled(
                " · 有变体超出上限（按轮检查，最多多花一轮）",
                Style::default().fg(Color::Yellow),
            ));
        }
        if count > 1 {
            head.push(Span::styled(format!(" · 第 {at}/{count} 次"), dim()));
        }
        let mut row = area.y;
        frame.render_widget(
            Paragraph::new(Line::from(head)),
            Rect::new(area.x, row, area.width, 1),
        );
        row += 1;
        if let Some(p) = trial.picked_variant {
            let reason = trial.pick_reason.clone().unwrap_or_default();
            frame.render_widget(
                Paragraph::new(fit(&format!("★ 选了 #{p}：{reason}"), area.width as usize))
                    .style(Style::default().fg(Color::Yellow)),
                Rect::new(area.x, row, area.width, 1),
            );
            row += 1;
        }
        row
    }

    /// The side-by-side table, one variant a row. Returns the rows drawn.
    pub(super) fn draw_rows(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        trial: &TrialView,
    ) -> u16 {
        let width = area.width as usize;
        let header: String = ["#", "模型", "结果", "验收", "花费", "时间", "轮", "ask"]
            .iter()
            .zip(COLS)
            .map(|(h, w)| cell(h, w))
            .collect::<String>()
            + "改动";
        let mut row = area.y;
        if row >= area.bottom() {
            return 0;
        }
        frame.render_widget(
            Paragraph::new(format!("  {}", fit(&header, width.saturating_sub(2)))).style(dim()),
            Rect::new(area.x, row, area.width, 1),
        );
        row += 1;
        self.hits.clear();
        let suggest = best(trial);
        let cur = self.cursor.min(trial.variants.len().saturating_sub(1));
        for (i, var) in trial.variants.iter().enumerate() {
            if row >= area.bottom() {
                break;
            }
            self.hits.push((row, i));
            let mark = if trial.picked_variant == Some(var.variant) {
                "★"
            } else if self.marked == Some(var.variant) {
                "◆"
            } else {
                " "
            };
            let lead = if i == cur { "▸" } else { " " };
            let style = if i == cur {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            let mut spans = vec![Span::raw(format!("{lead}{mark}"))];
            spans.extend(variant_cells(var, suggest == Some(var.variant)));
            frame.render_widget(
                Paragraph::new(Line::from(spans)).style(style),
                Rect::new(area.x, row, area.width, 1),
            );
            row += 1;
        }
        row - area.y
    }
}

/// The daemon's split of the budget: even, rounded down to a cent.
fn variant_cap(trial: &TrialView) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let n = trial.variants.len().max(1) as f64;
    (trial.budget_usd / n * 100.0).floor() / 100.0
}

/// Column widths: #, model:effort, outcome, verdict, cost, time, turns, asks; the diff takes the rest.
pub(super) const COLS: [usize; 8] = [3, 15, 7, 11, 7, 5, 4, 4];

pub(super) fn cell(s: &str, width: usize) -> String {
    let s = fit(s, width.saturating_sub(1));
    let pad = width.saturating_sub(s.width());
    format!("{s}{}", " ".repeat(pad))
}

pub(super) fn variant_cells(var: &Variant, suggested: bool) -> Vec<Span<'static>> {
    let (verdict, vstyle) = if super::data::verifying(var) {
        ("验收中…".to_owned(), Style::default().fg(Color::Cyan))
    } else {
        verdict_label(var.verify.as_ref())
    };
    let outcome_style = match var.outcome.as_str() {
        "failed" | "over_budget" => Style::default().fg(Color::Yellow),
        // It waits on the person.
        "asked" => Style::default().fg(Color::Red),
        "running" => Style::default().fg(Color::Cyan),
        _ => Style::default(),
    };
    let cost = var.cost_usd.map_or_else(|| "—".into(), |c| usd(c, false));
    let cost_style = if suggested {
        Style::default().fg(Color::Green)
    } else {
        Style::default()
    };
    let num = |x: Option<u32>| x.map_or_else(|| "—".into(), |x| x.to_string());
    vec![
        Span::raw(cell(&var.variant.to_string(), COLS[0])),
        Span::raw(cell(&model_effort(var), COLS[1])),
        Span::styled(
            cell(
                if super::data::verifying(var) {
                    "跑完"
                } else {
                    outcome_label(&var.outcome)
                },
                COLS[2],
            ),
            outcome_style,
        ),
        Span::styled(cell(&verdict, COLS[3]), vstyle),
        Span::styled(cell(&cost, COLS[4]), cost_style),
        Span::raw(cell(&duration(var.duration_sec), COLS[5])),
        Span::raw(cell(&num(var.turns), COLS[6])),
        Span::raw(cell(&num(var.asks), COLS[7])),
        Span::raw(diff_label(var.diff.as_ref())),
    ]
}

/// The cursor variant's detail: where its work is, and what the verifier said.
pub(super) fn draw_detail(frame: &mut Frame<'_>, area: Rect, trial: &TrialView, var: &Variant) {
    let mut lines = vec![Line::styled(
        format!("#{} {}", var.variant, model_effort(var)),
        Style::default().add_modifier(Modifier::BOLD),
    )];
    if let Some(b) = &var.branch {
        // A pick moves the variant's work onto the task's own branch (§21.5): its try branch is
        // gone, and the name to use from here on is the task's.
        let line = match picked_branch(b) {
            Some(task) if trial.picked_variant == Some(var.variant) => {
                format!("分支  {task}（已选，原 {b}）")
            }
            _ => format!("分支  {b}"),
        };
        lines.push(Line::raw(line));
    }
    if let Some(r) = &var.run {
        lines.push(Line::raw(format!("run   {r}")));
    }
    if let Some(x) = &var.verify {
        lines.push(Line::raw(format!(
            "验收  命令 {} · 结论 {}",
            x.commands.as_deref().unwrap_or("—"),
            x.verdict.as_deref().unwrap_or("—")
        )));
    }
    if best(trial) == Some(var.variant) && trial.picked_variant.is_none() {
        lines.push(Line::styled(
            "验收全过里最便宜的（只是建议，* 才算选）",
            Style::default().fg(Color::Green),
        ));
    }
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}

/// An estimate in whole cents, as the daemon rounds it: `usd` would show $0.050 for one variant
/// beside $0.15 for three, which reads as if they do not add up.
fn cents(x: f64) -> String {
    format!("~${x:.2}")
}

/// `captain/t_1-try-2` → `captain/t_1`: where a picked variant's work lives after the pick.
pub(super) fn picked_branch(variant_branch: &str) -> Option<&str> {
    let (task, k) = variant_branch.rsplit_once("-try-")?;
    (!k.is_empty() && k.bytes().all(|b| b.is_ascii_digit())).then_some(task)
}
