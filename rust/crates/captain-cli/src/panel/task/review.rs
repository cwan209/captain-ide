//! The plan review card (#138, #108, #157): what is being approved, what approve would refuse, and
//! its keys: `y` approves, `n` sends it back to Captain with a note (only a plan Captain submitted),
//! `p` twice keeps a split option. Pure: the frame draws the card's lines and sends the calls.

use captain_protocol::CaptainError;
use serde_json::{Value, json};

use super::plandata::{PlanData, PlanNode, ReviewAsk};

/// A plan Captain submitted carries this in its ask body (protocol `PLAN_REVIEW_SEND_BACK`); the
/// person's own plan does not, and has nobody to send it back to.
pub const SEND_BACK: &str = "Send it back to Captain";

/// What a key on the card asks of the frame.
#[derive(Debug, Clone, PartialEq)]
pub enum CardEffect {
    None,
    Flash {
        text: String,
        error: bool,
    },
    /// Send this call; `ok` is the notice on success. A refusal is shown with [`refusal`].
    Call {
        label: String,
        ok: String,
        method: &'static str,
        params: Value,
    },
    /// Open the one-line input; its text goes to [`send_back`].
    AskNote {
        ask_id: String,
        label: String,
    },
    /// `2`: the plan tab of this tree.
    OpenPlan,
}

fn note_author(author: &str) -> &'static str {
    match author {
        "captain" => "captain",
        "user" => "你",
        a if a.starts_with("run:") => "agent",
        _ => "备注",
    }
}

/// The card's body, line by line.
#[must_use]
pub fn card_lines(d: &PlanData, ask: &ReviewAsk) -> Vec<String> {
    // plan.submit's note follows a "---" line in the ask body.
    let note = ask.body.split("\n---\n").nth(1).map_or("", str::trim);
    let s = d.summary();
    // Captain speaks of subtasks; counting the root too made the card disagree with it.
    let root_draft = d.root().is_some_and(|r| r.phase == "draft");
    let kids = s.drafts.saturating_sub(usize::from(root_draft));
    let mut out = vec![if kids > 0 {
        format!("📝 计划草稿 · {kids} 个子任务")
    } else {
        "📝 计划草稿 · 1 个任务".to_owned()
    }];
    if s.options > 0 {
        out.push(format!(
            "🔀 有 {} 个拆分方案没选：在方案上按 p 两次选一个",
            s.options
        ));
    } else if !s.missing.is_empty() {
        out.push(format!(
            "⚠ {} 个缺 brief 或完成条件：{}",
            s.missing.len(),
            s.missing.join("、")
        ));
    } else {
        out.push("树在上面，j/k 看每个节点的 brief".to_owned());
    }
    let open = d.open_threads();
    if open > 0 {
        out.push(format!("💬 {open} 条评论没解决（2 进 plan 页看）"));
    }
    // Whoever ran plan.submit wrote the note: a person submitting by hand is not Captain.
    if !note.is_empty() {
        out.push(format!("{}：{note}", note_author(&ask.author)));
    }
    out
}

/// The key line at the bottom of the card.
#[must_use]
pub fn card_keys(ask: &ReviewAsk) -> &'static str {
    if ask.body.contains(SEND_BACK) {
        "y 批准  n 打回给 captain  x 不处理"
    } else {
        "y 批准  2 去 plan 页评论  x 不处理"
    }
}

/// `plan.approve` on the tree as shown (CAS on the root's version).
#[must_use]
pub fn approve(root: &PlanNode) -> CardEffect {
    CardEffect::Call {
        label: "批准".into(),
        ok: "已批准，开始按计划跑".into(),
        method: "plan.approve",
        params: json!({"id": root.id, "expectVersion": root.version}),
    }
}

/// The note typed after `n`: the answer to the review, which the daemon sends to Captain.
#[must_use]
pub fn send_back(ask_id: &str, text: &str) -> CardEffect {
    let text = text.trim();
    if text.is_empty() {
        return CardEffect::Flash {
            text: "打回要写一句为什么".into(),
            error: true,
        };
    }
    CardEffect::Call {
        label: "打回".into(),
        ok: "已打回，备注发给了 captain".into(),
        method: "ask.answer",
        params: json!({"id": ask_id, "text": text}),
    }
}

/// Keys on a node whose card is a plan review, and `p` on any node (#108). `armed` carries the
/// first `p` across presses; any other key disarms it.
#[derive(Debug, Default, Clone)]
pub struct Card {
    armed: Option<String>,
}

impl Card {
    pub fn disarm(&mut self) {
        self.armed = None;
    }

    pub fn key(
        &mut self,
        d: &PlanData,
        sel: &PlanNode,
        ask: Option<&ReviewAsk>,
        key: char,
    ) -> CardEffect {
        if key != 'p' {
            self.armed = None;
        }
        match (key, ask) {
            ('y', Some(_)) => d.root().map_or(CardEffect::None, approve),
            ('n', Some(a)) if a.body.contains(SEND_BACK) => CardEffect::AskNote {
                ask_id: a.id.clone(),
                label: "写打回的理由（发给 captain）".into(),
            },
            ('n', Some(_)) => CardEffect::Flash {
                text: "这是你自己拆的计划：y 批准，或按 2 去 plan 页评论".into(),
                error: false,
            },
            ('x', Some(a)) => CardEffect::Call {
                label: "不处理".into(),
                ok: "已不处理".into(),
                method: "ask.dismiss",
                params: json!({"id": a.id}),
            },
            ('2', _) => CardEffect::OpenPlan,
            ('p', _) => self.pick(sel),
            _ => CardEffect::None,
        }
    }

    /// #108: keep the selected plan option; the same key twice, like archiving.
    fn pick(&mut self, sel: &PlanNode) -> CardEffect {
        if !sel.is_option {
            return CardEffect::Flash {
                text: "选中一个 🔀 方案再按 p".into(),
                error: true,
            };
        }
        if self.armed.as_deref() != Some(sel.id.as_str()) {
            self.armed = Some(sel.id.clone());
            return CardEffect::Flash {
                text: format!(
                    "再按一次 p，选「{}」（其他方案归档，^b h 里还能看）",
                    sel.title
                ),
                error: false,
            };
        }
        self.armed = None;
        CardEffect::Call {
            label: "选方案".into(),
            ok: format!("已选「{}」，看一遍子任务再批准计划", sel.title),
            method: "plan.pick",
            params: json!({"id": sel.id, "expectVersion": sel.version}),
        }
    }
}

/// The plan review card for the task page's node detail (tab 1): reads its own plan data through
/// the frame, says what the review is about, and takes `y`/`n`/`x`/`2` on the reviewed node and
/// `p` twice on a split option. Each method returns `None` when the key, tag or node is not its.
#[derive(Debug)]
pub struct ReviewCard {
    feed: super::planfetch::Feed,
    tags: super::plan::Tags,
    card: Card,
}

impl Default for ReviewCard {
    fn default() -> Self {
        Self {
            feed: super::planfetch::Feed::new("rc:"),
            tags: super::plan::Tags::new("rc:"),
            card: Card::default(),
        }
    }
}

/// What the card shows: its body lines and the key line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardView {
    pub title: String,
    pub lines: Vec<String>,
    pub keys: &'static str,
}

impl ReviewCard {
    pub fn disarm(&mut self) {
        self.card.disarm();
    }

    /// Call from the view's `changed`.
    pub fn changed(&mut self, cx: &super::Cx<'_>) -> super::Effect {
        self.feed.changed(cx)
    }

    /// Call from the view's `reply` first; `Some` means the tag was the card's.
    pub fn reply(
        &mut self,
        tag: &str,
        result: Result<Value, CaptainError>,
    ) -> Option<super::Effect> {
        if let Some(e) = self.tags.reply(tag, &result) {
            return Some(e);
        }
        self.feed.reply(tag, result).then_some(super::Effect::None)
    }

    /// Call from the view's `prompted` first.
    pub fn prompted(&mut self, tag: &str, text: &str) -> Option<super::Effect> {
        self.tags.prompted(tag, text)
    }

    /// The open plan review on the selected node.
    #[must_use]
    pub fn ask(&self, cx: &super::Cx<'_>) -> Option<&ReviewAsk> {
        self.feed
            .data
            .reviews
            .iter()
            .find(|a| a.task_id.as_deref() == Some(cx.sel))
    }

    /// The card for the selected node, when a plan review waits on it.
    #[must_use]
    pub fn view(&self, cx: &super::Cx<'_>) -> Option<CardView> {
        let ask = self.ask(cx)?;
        Some(CardView {
            title: "needs you · 计划评审".into(),
            lines: card_lines(&self.feed.data, ask),
            keys: card_keys(ask),
        })
    }

    /// The options to pick on the selected node (#108), for the detail: what `p` does there.
    #[must_use]
    pub fn option_hint(&self, cx: &super::Cx<'_>) -> Option<String> {
        let d = &self.feed.data;
        let n = d.node(cx.sel)?;
        if n.is_option && n.archived_at.is_none() {
            return Some("p 两次选这个方案（其他方案归档）".into());
        }
        let options = d
            .live()
            .filter(|k| k.parent_id.as_deref() == Some(cx.sel) && k.is_option)
            .count();
        (n.phase == "draft" && options > 0).then(|| {
            format!("{options} 个拆法待选：选中一个 🔀 方案，按 p 两次用它，其余方案归档。")
        })
    }

    /// A key on tab 1. `None` leaves it to the view.
    pub fn key(
        &mut self,
        key: &crossterm::event::KeyEvent,
        cx: &super::Cx<'_>,
    ) -> Option<super::Effect> {
        let crossterm::event::KeyCode::Char(c) = key.code else {
            self.card.armed = None;
            return None;
        };
        let d = &self.feed.data;
        let sel = d.node(cx.sel)?.clone();
        let ask = self.ask(cx).cloned();
        let mine = match c {
            'y' | 'n' | 'x' | '2' => ask.is_some(),
            'p' => sel.is_option,
            _ => false,
        };
        if !mine {
            self.card.armed = None;
            return None;
        }
        Some(match self.card.key(d, &sel, ask.as_ref(), c) {
            CardEffect::OpenPlan => super::Effect::Tab(1),
            e => self.tags.effect(e.into()),
        })
    }
}

/// `plan.approve`'s refusal in the TUI's language: each leaf and what it lacks (§9 #10).
#[must_use]
pub fn refusal(e: &CaptainError) -> String {
    let problems = e
        .body
        .data
        .as_ref()
        .and_then(|d| d.get("problems"))
        .and_then(Value::as_array);
    let Some(problems) = problems else {
        return format!("批准失败：{}", e.body.message);
    };
    let parts: Vec<String> = problems
        .iter()
        .map(|p| {
            let kind = p.get("problem").and_then(Value::as_str).unwrap_or("");
            let msg = p.get("message").and_then(Value::as_str).unwrap_or("");
            let what = match kind {
                "no_brief" => "缺 brief",
                "no_acceptance" => "缺完成条件",
                "deadlock" => "依赖成环，永远开始不了",
                "parent_is_draft" => "上级计划还是草稿",
                "unpicked_options" => "还有没选的拆分方案",
                // A newer daemon may add kinds: those show by name.
                k => k,
            };
            // The daemon's message starts with the task's title in quotes.
            let title = msg
                .strip_prefix('"')
                .and_then(|m| m.split_once('"'))
                .map(|(t, _)| t);
            title.map_or_else(|| what.to_owned(), |t| format!("「{t}」{what}"))
        })
        .collect();
    format!("批准被拒：{}", parts.join("；"))
}

#[cfg(test)]
mod tests {
    use super::super::plandata::fixtures::node;
    use super::*;
    use captain_protocol::ErrorCode;

    fn tree() -> PlanData {
        let mut page = node("t_b", Some("t_r"), "登录页面");
        page.acceptance = String::new();
        PlanData {
            root_id: "t_r".into(),
            nodes: vec![
                node("t_r", None, "登录改版"),
                node("t_a", Some("t_r"), "后端接口"),
                page,
            ],
            ..PlanData::default()
        }
    }

    fn ask(author: &str, body: &str) -> ReviewAsk {
        ReviewAsk {
            id: "a_1".into(),
            task_id: Some("t_r".into()),
            kind: "plan_review".into(),
            author: author.into(),
            body: body.into(),
        }
    }

    #[test]
    fn card_says_what_approve_would_refuse() {
        let d = tree();
        let a = ask(
            "captain",
            &format!("Review. {SEND_BACK}.\n---\n页面按设计稿做了"),
        );
        let lines = card_lines(&d, &a);
        assert_eq!(lines[0], "📝 计划草稿 · 2 个子任务");
        assert_eq!(lines[1], "⚠ 1 个缺 brief 或完成条件：登录页面");
        assert_eq!(lines[2], "captain：页面按设计稿做了");
        assert_eq!(card_keys(&a), "y 批准  n 打回给 captain  x 不处理");
        let mine = ask("user", "Review.\n---\n页面按设计稿做了");
        assert_eq!(card_lines(&d, &mine)[2], "你：页面按设计稿做了");
        assert_eq!(card_keys(&mine), "y 批准  2 去 plan 页评论  x 不处理");
    }

    #[test]
    fn n_sends_back_only_captains_plans() {
        let d = tree();
        let mut card = Card::default();
        let sel = d.nodes[1].clone();
        let a = ask("captain", SEND_BACK);
        assert!(matches!(
            card.key(&d, &sel, Some(&a), 'n'),
            CardEffect::AskNote { .. }
        ));
        let mine = ask("user", "Review");
        assert!(matches!(
            card.key(&d, &sel, Some(&mine), 'n'),
            CardEffect::Flash { error: false, .. }
        ));
        assert!(matches!(
            send_back("a_1", "  "),
            CardEffect::Flash { error: true, .. }
        ));
        let CardEffect::Call { method, .. } = card.key(&d, &sel, Some(&a), 'y') else {
            panic!("y approves");
        };
        assert_eq!(method, "plan.approve");
    }

    #[test]
    fn p_twice_picks_an_option() {
        let mut d = tree();
        d.nodes[1].is_option = true;
        let mut card = Card::default();
        let opt = d.nodes[1].clone();
        assert!(matches!(
            card.key(&d, &d.nodes[2].clone(), None, 'p'),
            CardEffect::Flash { error: true, .. }
        ));
        assert!(matches!(
            card.key(&d, &opt, None, 'p'),
            CardEffect::Flash { error: false, .. }
        ));
        let CardEffect::Call { method, .. } = card.key(&d, &opt, None, 'p') else {
            panic!("second p picks");
        };
        assert_eq!(method, "plan.pick");
        // Anything in between disarms.
        card.key(&d, &opt, None, 'p');
        card.key(&d, &opt, None, 'j');
        assert!(matches!(
            card.key(&d, &opt, None, 'p'),
            CardEffect::Flash { .. }
        ));
    }

    #[test]
    fn review_card_shows_on_the_reviewed_node_and_takes_its_keys() {
        use super::super::testing::key;
        use super::super::{Cx, Effect};
        let mut rc = ReviewCard::default();
        rc.feed.data = tree();
        rc.feed.data.reviews.push(ask("captain", SEND_BACK));
        let data = crate::panel::model::Data::default();
        let on_root = Cx {
            data: &data,
            root: "t_r",
            sel: "t_r",
        };
        let card = rc.view(&on_root).unwrap();
        assert_eq!(card.lines[0], "📝 计划草稿 · 2 个子任务");
        let Some(Effect::Prompt { tag, .. }) = rc.key(&key('n'), &on_root) else {
            panic!("n asks for a note");
        };
        let Some(Effect::Call { method, .. }) = rc.prompted(&tag, "要设计稿") else {
            panic!("the note answers the review");
        };
        assert_eq!(method, "ask.answer");
        assert_eq!(rc.key(&key('2'), &on_root), Some(Effect::Tab(1)));
        // Another node has no card, and its keys are the view's.
        let on_leaf = Cx {
            data: &data,
            root: "t_r",
            sel: "t_a",
        };
        assert!(rc.view(&on_leaf).is_none());
        assert_eq!(rc.key(&key('y'), &on_leaf), None);
        assert_eq!(rc.key(&key('p'), &on_leaf), None);
    }

    #[test]
    fn refusal_names_each_node() {
        let mut e = CaptainError::new(ErrorCode::Validation, "plan not approvable");
        e.body.data = Some(json!({"problems": [
            {"taskId": "t_b", "problem": "no_acceptance", "message": "\"登录页面\" has no acceptance"},
            {"taskId": "t_r", "problem": "something_new", "message": "x"}
        ]}));
        assert_eq!(
            refusal(&e),
            "批准被拒：「登录页面」缺完成条件；something_new"
        );
    }
}
