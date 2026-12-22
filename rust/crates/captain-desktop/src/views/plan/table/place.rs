//! Keeps the open editor on the text it was opened on while the tree changes under it: by its line
//! number alone, an edit landed on whatever line had moved there (P3, 12/22).

use super::super::data::PlanData;
use super::rows::lines;
use super::view::Target;
use crate::tf;

/// Where the editor is now, and what to tell the person if that changed.
pub(super) struct Kept {
    pub target: Option<Target>,
    pub notice: Option<String>,
}

/// `written` is what the person typed and did not keep yet.
pub(super) fn keep_place(
    target: Target,
    was: &PlanData,
    now: &PlanData,
    written: Option<&str>,
) -> Kept {
    let quiet = |target| Kept {
        target,
        notice: None,
    };
    let Some(n) = now.node(target.task()) else {
        let title = was.node(target.task()).map_or("", |n| n.title.as_str());
        return Kept {
            target: None,
            notice: written.map(|w| {
                tf!(
                    "「{title}」已经不在了，刚才写的没有存：{w}",
                    "“{title}” is gone; what you wrote was not saved: {w}"
                )
            }),
        };
    };
    match target {
        Target::Line(id, at, text) => {
            let all = lines(&n.acceptance);
            let same = |i: &usize| all.get(*i).is_some_and(|l| l.text == text);
            // Of two lines that say the same, the one nearest to where it was.
            let found = (0..all.len()).filter(same).min_by_key(|i| i.abs_diff(at));
            match (found, written) {
                (Some(i), _) => quiet(Some(Target::Line(id, i, text))),
                (None, None) => quiet(None),
                (None, Some(_)) => Kept {
                    target: Some(Target::NewLine(id)),
                    notice: Some(tf!(
                        "正在改的那条「{text}」刚被别处改掉了；你写的还在框里，按回车会加成新的一条",
                        "The line you were editing, “{text}”, was just changed elsewhere; your words are still in the box, and Enter adds them as a new line"
                    )),
                },
            }
        }
        Target::Title(id) => {
            let changed = was.node(&id).is_some_and(|w| w.title != n.title);
            let notice = (changed && written.is_some()).then(|| {
                tf!(
                    "标题刚被别处改成「{}」；按回车会换成你写的，按 Esc 不改",
                    "The title was just changed elsewhere to “{}”; Enter replaces it with yours, Esc leaves it",
                    n.title
                )
            });
            Kept {
                target: Some(Target::Title(id)),
                notice,
            }
        }
        other => quiet(Some(other)),
    }
}
