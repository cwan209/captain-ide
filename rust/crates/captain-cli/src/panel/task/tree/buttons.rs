//! The tree tab's buttons: the card that waits on the selected node first (it is what the person
//! came for), then the node's everyday actions. Each sends the key its hint names.

use crossterm::event::KeyCode;

use super::super::Cx;
use super::super::asks::{decidable_in_captain, leader_for};
use super::super::review::SEND_BACK;
use super::TreeView;
use super::helpers::live;
use crate::panel::buttons::Button;
use crate::panel::model::Node;

/// The step that moves the selected node on, by its state: approve a draft, start what has not
/// run, talk to what runs, check what ran. Nothing for a closed node.
fn primary(cx: &Cx<'_>, n: &Node) -> Option<Button> {
    if matches!(n.intent.as_str(), "done" | "cancelled") || n.is_option {
        return None;
    }
    if n.phase == "draft" {
        return Some(Button::ch("📝", "去批准", "2", '2').primary());
    }
    Some(match cx.data.run_of(n) {
        Some(r) if live(r) => Button::ch("💬", "发消息", "i", 'i').primary(),
        Some(_) if n.verdict.is_none() => Button::ch("🔍", "验收", "t t", 't').primary(),
        Some(_) => return None,
        None => Button::ch("🚀", "开始", "g g", 'g').primary(),
    })
}

impl TreeView {
    pub(super) fn button_list(&self, cx: &Cx<'_>) -> Vec<Button> {
        // The menu's items are buttons already, and on a short page it needs the bar's row.
        if self.menu.is_some() {
            return Vec::new();
        }
        if self.asks.input.is_some() {
            return vec![
                Button::new("✅", "发送", "⏎", KeyCode::Enter),
                Button::new("❌", "取消", "Esc", KeyCode::Esc),
            ];
        }
        let Some(n) = cx.sel_node() else {
            return Vec::new();
        };
        // One thing to do now, then the few everyday ones; the rest is in the menu (m, right
        // click) and `?` (Luke 12/20: everything at one weight hid what mattered).
        let mut out = self.card_buttons(cx);
        if out.is_empty() {
            out.extend(primary(cx, n));
        }
        out.push(Button::new("🤖", "agent", "⏎", KeyCode::Enter));
        if n.phase == "draft" || cx.data.run_of(n).is_none() {
            out.push(Button::ch("🌱", "子任务", "+", '+'));
        }
        out.push(Button::ch("🧰", "操作", "m", 'm'));
        if cx.data.asks().next().is_some() {
            out.push(Button::ch("👉", "下一件", "]", ']'));
        }
        out
    }

    /// The plan review card's or the Needs-you card's answers, as on the card's key line.
    fn card_buttons(&self, cx: &Cx<'_>) -> Vec<Button> {
        if let Some(ask) = self.card.ask(cx) {
            let mut out = vec![Button::ch("✅", "批准", "y", 'y').urgent()];
            if ask.body.contains(SEND_BACK) {
                out.push(Button::ch("🔙", "打回", "n", 'n').urgent());
            } else {
                out.push(Button::ch("📝", "去评论", "2", '2').urgent());
            }
            out.push(Button::ch("🙅", "不处理", "x", 'x').urgent());
            return out;
        }
        let Some(n) = cx.sel_node() else {
            return Vec::new();
        };
        let Some(a) = self.asks.card_ask(cx.data, n) else {
            return Vec::new();
        };
        let out = match a.kind.as_str() {
            "permission" if !decidable_in_captain(a) => {
                vec![Button::ch("💻", "接管终端", "y", 'y')]
            }
            "permission" => {
                let mut v = vec![
                    Button::ch("✅", "允许", "y y", 'y'),
                    Button::ch("🚫", "拒绝", "n", 'n'),
                ];
                if leader_for(cx.data, n).is_some() {
                    v.push(Button::ch("📨", "转 leader", "r", 'r'));
                }
                v
            }
            "verify_fail" => vec![
                Button::ch("🔁", "重验", "t t", 't'),
                Button::ch("💬", "回答", "a", 'a'),
                Button::ch("🙅", "不处理", "x", 'x'),
            ],
            _ => vec![
                Button::ch("💬", "回答", "a", 'a'),
                Button::ch("🙅", "不处理", "x", 'x'),
            ],
        };
        out.into_iter().map(Button::urgent).collect()
    }
}
