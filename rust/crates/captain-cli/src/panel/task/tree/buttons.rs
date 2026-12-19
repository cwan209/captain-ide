//! The tree tab's buttons: the card that waits on the selected node first (it is what the person
//! came for), then the node's everyday actions. Each sends the key its hint names.

use crossterm::event::KeyCode;

use super::super::Cx;
use super::super::asks::{decidable_in_captain, leader_for};
use super::super::review::SEND_BACK;
use super::TreeView;
use crate::panel::buttons::Button;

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
        let mut out = self.card_buttons(cx);
        if n.phase == "draft" && out.is_empty() {
            out.push(Button::ch("📝", "去批准", "2", '2').urgent());
        }
        out.extend([
            Button::ch("🧰", "操作", "m", 'm'),
            Button::new("🤖", "agent", "⏎", KeyCode::Enter),
            Button::ch("🌱", "子任务", "+", '+'),
            Button::ch("💬", "发消息", "i", 'i'),
        ]);
        if n.phase != "draft" {
            out.push(Button::ch("🔍", "验收", "t t", 't'));
        }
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
