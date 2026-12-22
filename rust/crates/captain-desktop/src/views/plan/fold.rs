//! The task's own brief and done-when, folded on the Plan page. The person wrote or approved them
//! already, the prose repeats their decisions and every subtask its share, so one plan told the
//! same thing up to four times over four screens (Mac mini 12/22). Folded, the page starts with
//! what there is to approve.

use std::ops::Range;

use super::anchor::{highlights, spans};
use super::data::{Field, PlanData};
use super::table::rows::lines;
use crate::tf;

/// Below this many lines there is nothing to win by folding.
const SHORT: usize = 4;

/// The part of PLAN.md to fold, in file offsets: from under the title to the plan's heading.
/// `None` while there is no plan to read instead, or when an open comment sits in it.
#[must_use]
pub fn region(d: &PlanData) -> Option<Range<usize>> {
    let doc = d.doc.as_ref()?;
    if doc.prose().trim().is_empty() || !d.nodes.iter().any(|n| n.id != d.root_id && n.live()) {
        return None;
    }
    let md = doc.markdown.as_str();
    let mine = spans(d, doc);
    let at = |f: Field| {
        mine.iter()
            .find(|s| s.task_id == d.root_id && s.field == f)
            .map(|s| s.range.clone())
    };
    let start = at(Field::Title)?.end;
    let end = md.get(..at(Field::PlanProse)?.start)?.rfind("## Plan")?;
    let body = md.get(start..end)?;
    let long = body.lines().filter(|l| !l.trim().is_empty()).count() >= SHORT;
    let talked = highlights(d, doc)
        .iter()
        .any(|(_, r)| r.start < end && r.end > start);
    (long && !talked).then_some(start..end)
}

/// The button that opens and closes it.
#[must_use]
pub fn label(d: &PlanData, open: bool) -> String {
    let n = d.root().map_or(0, |r| lines(&r.acceptance).len());
    let mark = if open { "▾" } else { "▸" };
    tf!(
        "{mark} 任务说明和完成条件（{n} 条）",
        "{mark} Brief and done-when ({n})"
    )
}

#[cfg(test)]
mod tests {
    use super::super::data::{Plan, PlanDoc, PlanNode, Section};
    use super::super::labels::shown;
    use super::*;

    const MD: &str = "# 笔记\n\n加标签\n还要能搜\n\n**Done when**\n\n1. 能存\n2. 能搜\n\n## Plan\n\n标签放在文字后面\n";

    fn data() -> PlanData {
        let node = |id: &str, title: &str| PlanNode {
            id: id.into(),
            title: title.into(),
            ..PlanNode::default()
        };
        let section = |field, line, col| Section {
            task_id: "t_1".into(),
            field,
            line,
            col,
        };
        PlanData {
            root_id: "t_1".into(),
            nodes: vec![node("t_1", "笔记"), node("t_2", "存")],
            doc: Some(PlanDoc {
                plan: Some(Plan {
                    prose: "标签放在文字后面".into(),
                    version: 1,
                }),
                markdown: MD.into(),
                sections: vec![
                    section(Field::Title, 0, 2),
                    section(Field::PlanProse, 12, 0),
                ],
            }),
            ..PlanData::default()
        }
    }

    #[test]
    fn the_brief_folds_once_there_is_a_plan_and_offsets_still_match() {
        let mut d = data();
        let r = region(&d).unwrap_or(0..0);
        let s = shown(MD).without(&r);
        assert_eq!(s.text, "# 笔记\n\n## 计划\n\n标签放在文字后面\n");
        let (from, to) = (
            MD.find("放在").unwrap_or_default(),
            s.text.find("放在").unwrap_or_default(),
        );
        assert_eq!((s.to_shown(from), s.to_source(to)), (to, from));
        d.nodes.truncate(1);
        assert_eq!(region(&d), None, "no subtasks: the brief is the plan");
    }
}
