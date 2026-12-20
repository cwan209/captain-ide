//! Keys that are not on the button bar: `g g` starts a run, `?` lists every key of the tab.

use serde_json::json;

use super::super::Effect;
use super::TreeView;
use crate::panel::model::Node;

/// Every key of the tree tab, grouped as the menu is: the bar shows a few, this shows them all.
const HELP: &[&str] = &[
    "移动",
    "  ↑↓ / j k   选节点          ← → / h l   收起 / 展开",
    "  v          树 ↔ 方框图      ] / }       下一件等你的事 / 下一棵树",
    "  ⏎          到 agent 窗格    Esc        关掉打开的东西；没有就回主页",
    "",
    "常用",
    "  g g        开始（起一个 run）",
    "  i          给它发消息",
    "  t t        验收（跑 verifier）",
    "  +          加子任务",
    "  m / 右键   操作菜单（全部操作都在里面）",
    "",
    "修改",
    "  s / o / E  换大小 / 模型 / effort",
    "  M          移到别的任务下（先 M 标记，再到目标上按 M）",
    "  b          设依赖（先 b 标记先做的，再到后做的上按 b）",
    "",
    "收起来",
    "  d d        删除（整棵）",
    "",
    "草稿",
    "  2 然后 y y  到 plan 页批准",
    "",
    "数字 1–5 切换 tab；⌥H 在任何窗格都回主页",
];

pub(super) fn help() -> Effect {
    Effect::Overlay {
        title: "任务 tab 的全部按键".into(),
        lines: HELP.iter().map(|l| (*l).to_owned()).collect(),
        diff: false,
    }
}

impl TreeView {
    /// A run costs money: a stray `g` only asks, as `t` does for a verifier.
    pub(super) fn start_key(&mut self, n: &Node) -> Effect {
        if n.phase == "draft" {
            return Effect::error(vec!["草稿还没批准：按 2 到 plan 页，y 按两次批准".into()]);
        }
        let tag = format!("start:{}", n.id);
        if self.armed.as_deref() != Some(tag.as_str()) {
            self.armed = Some(tag);
            return Effect::info(format!("再按一次 g 开始「{}」（会起一个 run）", n.title));
        }
        self.armed = None;
        Effect::call(
            format!("启动「{}」", n.title),
            "run.start",
            json!({"taskId": n.id}),
        )
    }
}

impl super::Item {
    /// The menu's group: 0 常用, 1 修改, 2 状态, 3 收起来.
    pub(super) const fn group(self) -> usize {
        match self {
            Self::Stop | Self::Start | Self::Verify | Self::Child | Self::Eval => 0,
            Self::Rename
            | Self::Brief
            | Self::Acceptance
            | Self::Model
            | Self::Move
            | Self::Dep => 1,
            Self::Reopen | Self::Done | Self::Blocked | Self::Cancel | Self::Rerun => 2,
            Self::Archive | Self::ArchiveForce | Self::Delete => 3,
        }
    }

    /// The key that does the same off the menu, shown at the item's right.
    pub(super) const fn key(self) -> &'static str {
        match self {
            Self::Start => "g g",
            Self::Verify => "t t",
            Self::Child => "+",
            Self::Model => "o",
            Self::Move => "M",
            Self::Dep => "b",
            Self::Delete => "d d",
            _ => "",
        }
    }
}

pub(super) const GROUPS: [&str; 4] = ["常用", "修改", "状态", "收起来"];
