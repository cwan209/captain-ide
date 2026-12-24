//! Moving around in [`super::RepoView`]: text search, ⌘-click on a name, and back again.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::diff::{DiffLinePosition, DiffSide, DiffTextPosition};
use gpui_kit::prelude::*;
use gpui_kit::{Modifiers, ScrollStrategy, SharedString};

use super::super::jump::{
    Found, Place, closest_above, definition_call, definitions, name_at, text_call, uses_call,
    variable_call,
};
use super::super::model::parse;
use super::{LEAD, RepoView, Shown};
use crate::views::Call;
use crate::views::problem::reason;
use crate::{t, tf};

/// Lines found, listed in place of the tree until the person closes them.
pub(super) struct Places {
    pub title: SharedString,
    /// Still searching, nothing found, or why it failed.
    pub note: Option<SharedString>,
    pub items: Rc<Vec<Place>>,
}

/// Where to be in a file once it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Goal {
    /// A line someone went to: marked, with a little room over it.
    Line(u32),
    /// The line that was at the top.
    Top(u32),
}

impl Goal {
    /// The line to have at the top.
    pub fn top(self) -> u32 {
        match self {
            Self::Line(n) => n.saturating_sub(LEAD).max(1),
            Self::Top(n) => n,
        }
    }

    pub const fn line(self) -> Option<u32> {
        match self {
            Self::Line(n) => Some(n),
            Self::Top(_) => None,
        }
    }
}

/// Files left behind, with the line at the top of each.
#[derive(Default)]
pub(super) struct Trail {
    pub back: Vec<(String, u32)>,
    pub ahead: Vec<(String, u32)>,
}

/// The name under the pointer while ⌘ is held.
pub(super) type Link = (DiffLinePosition, Range<usize>);

impl RepoView {
    fn here(&self, cx: &gpui_kit::App) -> Option<(String, u32)> {
        let Shown::File(f) = &self.shown else {
            return None;
        };
        if let Some(line) = f.drawn(self.held).and_then(|i| i.top_line(cx)) {
            return Some((f.path.clone(), line));
        }
        let top = f.state.read(cx).top_visible_line(DiffSide::Modified);
        let top = top.and_then(|l| u32::try_from(l.line()).ok()).unwrap_or(1);
        Some((f.path.clone(), top))
    }

    /// The file on screen can be gone back to.
    pub(super) fn leave(&mut self, cx: &gpui_kit::App) {
        if let Some(here) = self.here(cx) {
            self.trail.back.push(here);
            self.trail.ahead.clear();
        }
    }

    pub(super) fn go_to(&mut self, p: &Place, cx: &mut Context<Self>) {
        self.leave(cx);
        self.goal = Some((p.path.clone(), Goal::Line(p.line)));
        self.show(p.path.clone(), cx);
    }

    pub(super) fn step(&mut self, back: bool, cx: &mut Context<Self>) {
        let here = self.here(cx);
        let (from, to) = if back {
            (&mut self.trail.back, &mut self.trail.ahead)
        } else {
            (&mut self.trail.ahead, &mut self.trail.back)
        };
        let Some((path, top)) = from.pop() else {
            return;
        };
        to.extend(here);
        self.goal = Some((path.clone(), Goal::Top(top)));
        self.show(path, cx);
    }

    pub(super) fn close_places(&mut self, cx: &mut Context<Self>) {
        self.places = None;
        self.find_row();
        cx.notify();
    }

    fn list_places(&mut self, title: SharedString, note: Option<SharedString>, items: Vec<Place>) {
        self.places = Some(Places {
            title,
            note,
            items: Rc::new(items),
        });
        self.places_scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    /// Runs a search. `done` is not called when the person has asked for another one since.
    fn look(
        &mut self,
        call: &Call,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<Found, SharedString>, &mut Context<Self>) + 'static,
    ) {
        self.looks += 1;
        let look = self.looks;
        Self::send(call, cx, move |this, reply, cx| {
            if this.looks == look {
                let found = reply.and_then(|v| parse::<Found>("code.search", v));
                done(this, found.map_err(|e| reason(&e).into()), cx);
            }
        });
    }

    fn found(&mut self, title: SharedString, found: Result<Found, SharedString>) {
        let (note, items) = match found {
            Err(why) => (Some(why), Vec::new()),
            Ok(f) if f.items.is_empty() => {
                (Some(t!("没有找到", "Nothing found").into()), Vec::new())
            }
            Ok(f) => {
                let cut = tf!(
                    "太多了，只列出前 {} 行",
                    "Too many: only the first {} lines are listed",
                    f.items.len()
                );
                (f.truncated.then(|| cut.into()), f.items)
            }
        };
        self.list_places(title, note, items);
    }

    /// The typed words, searched in the files themselves.
    pub(super) fn search_text(&mut self, cx: &mut Context<Self>) {
        let typed = self.typed.trim().to_owned();
        if typed.is_empty() {
            return;
        }
        let title: SharedString = tf!("内容里有“{typed}”的行", "Lines with “{typed}”").into();
        let searching = t!("正在搜索…", "Searching…").into();
        self.list_places(title.clone(), Some(searching), Vec::new());
        let call = text_call(&self.task_id, &typed);
        self.look(&call, cx, move |this, found, _| this.found(title, found));
        cx.notify();
    }

    /// ⌘-click: to where the name is defined; to a list when there are several, or none and only
    /// the lines that use it. `false` when that was no name.
    pub(super) fn jump(&mut self, at: &DiffTextPosition, cx: &mut Context<Self>) -> bool {
        let Some(name) = name_at(at.text(), at.offset()).map(|r| at.text()[r].to_owned()) else {
            return false;
        };
        let path = at.position().path().to_string();
        // A removed line is in no file any more; its number would hide a line that is.
        let line = match at.position().side() {
            DiffSide::Modified => u32::try_from(at.position().line()).unwrap_or(0),
            DiffSide::Original => 0,
        };
        self.link = None;
        let call = definition_call(&self.task_id, &name);
        self.look(&call, cx, move |this, found, cx| {
            let (cut, found) = match found {
                Ok(f) => (f.truncated, definitions(f.items, &path, line)),
                Err(why) => {
                    this.found(name.into(), Err(why));
                    return;
                }
            };
            match found.as_slice() {
                [one] if !cut => this.go_to(one, cx),
                [] => this.variable(name, &path, line, cx),
                _ => {
                    let title = tf!("“{name}”可能在这些地方定义", "“{name}” may be defined here");
                    let found = Found {
                        items: found,
                        truncated: cut,
                    };
                    this.found(title.into(), Ok(found));
                }
            }
        });
        true
    }

    /// To the variable `name` defined above in the same file, else a list of the lines with it.
    fn variable(&mut self, name: String, path: &str, line: u32, cx: &mut Context<Self>) {
        let call = variable_call(&self.task_id, &name, path);
        self.look(&call, cx, move |this, found, cx| {
            if let Some(one) = found.ok().and_then(|f| closest_above(f.items, line)) {
                this.go_to(&one, cx);
                return;
            }
            let title = tf!("用到“{name}”的行", "Lines that use “{name}”");
            let call = uses_call(&this.task_id, &name);
            this.look(&call, cx, move |this, found, _| {
                this.found(title.into(), found);
            });
        });
    }

    /// Underlines the name under the pointer while ⌘ is held.
    pub(super) fn hover(
        &mut self,
        at: Option<&DiffTextPosition>,
        keys: Modifiers,
        cx: &mut Context<Self>,
    ) {
        let link = at
            .filter(|_| keys.secondary(cx))
            .and_then(|at| Some((at.position().clone(), name_at(at.text(), at.offset())?)));
        if link != self.link {
            self.link = link;
            cx.notify();
        }
    }
}
