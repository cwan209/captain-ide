//! The task table as a GPUI view: one row per task and a box that adds a task. Cells
//! edit in place: click a title or a done-when line to type over it (Enter keeps it, Esc drops it),
//! click size, model or effort to step through the choices. What each edit sends is decided in
//! `ops.rs`/`shape.rs`; the page that owns the table sends it (`TableEvent::Edit`).

use std::cell::{Cell as Shared, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, Focusable as _, KeyDownEvent, MouseButton,
    Pixels, Point, Subscription, TestSupportExt as _, Window, canvas, div, px,
};
use serde::{Deserialize, Serialize};

use super::super::data::PlanData;
use super::super::edits::split;
use super::super::marked::Marks;
use super::super::sections::Section;
use super::ops::{Edit, add_after, add_line, add_top, edit_line, rename};
use super::place::keep_place;
use super::rows::{TaskRow, rows};
use crate::t;
use crate::ui::kept;
use crate::ui::tone::Tone;
use crate::ui::typing::sends;

pub(super) const NUMBER_W: f32 = 56.;
/// The box for a new title. The column itself takes the room the others leave, at least the least.
pub(super) const TITLE_W: f32 = 220.;
pub(super) const TITLE_MIN: f32 = 120.;
pub(super) const FOLD_W: f32 = 24.;
pub(super) const TALK_W: f32 = 40.;

/// What the one in-place editor is typing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Target {
    Title(String),
    /// A done-when line: where it is, and what it says, so it is found again when the list around
    /// it changes.
    Line(String, usize, String),
    NewLine(String),
    /// A new task right after this one.
    After(String),
    /// A new subtask under this one.
    Child(String),
}

impl Target {
    pub(super) fn task(&self) -> &str {
        match self {
            Self::Title(id)
            | Self::Line(id, ..)
            | Self::NewLine(id)
            | Self::After(id)
            | Self::Child(id) => id,
        }
    }
}

/// A cell being typed over, kept while the page is built again or the app is closed.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Cell {
    target: Target,
    text: String,
    before: String,
}

/// Words typed for an edit, to go back where they were typed if it is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Typed {
    /// The cell; `None` is the box that adds a task.
    pub target: Option<Target>,
    pub text: String,
}

/// What the table asks of the page around it.
#[derive(Debug, Clone, PartialEq)]
pub enum TableEvent {
    Edit(Edit),
    /// An edit that was typed.
    Typed(Edit, Typed),
    /// A notice for the page's notice line: (text, is an error).
    Notice(String, bool),
    /// The person wants to comment on this task.
    Comment(String),
    /// The person selected these bytes of a task's brief, here.
    Words(String, Range<usize>, Option<Point<Pixels>>),
    /// The person clicked the count of a task's open comments, here.
    Talk(String, Point<Pixels>),
    /// The person wants the form with this task's brief, done-when lines, model and effort.
    Form(String),
    /// The person wants this task broken down further, or no longer.
    BreakDown(String),
    /// The person clicked a link in a task's brief.
    Link(String),
    /// The cell that had the keyboard is gone, and nothing else has it.
    Left,
}

pub struct TaskTable {
    pub(super) data: PlanData,
    pub(super) rows: Vec<TaskRow>,
    pub(super) editing: Option<Target>,
    pub(super) editor: Entity<InputState>,
    /// The cell's text when the editor opened on it.
    before: String,
    /// An edit from before the page was built again, until its task is read.
    resume: Option<Cell>,
    /// What the cell being edited is kept under.
    kept_as: String,
    add: Entity<InputState>,
    /// Where the box that adds a task ends, as last drawn.
    add_ends: Rc<Shared<Pixels>>,
    /// Where the table starts, and each of its rows, as last drawn.
    pub(super) top: Rc<Shared<Pixels>>,
    pub(super) starts: Rc<RefCell<HashMap<String, Pixels>>>,
    /// Rows came since the page last looked.
    grown: bool,
    /// The row whose right-click menu is open, shaded so the menu reads as that row's (Mac mini
    /// 12/21: a tall menu shifted to fit the window looked like it belonged to another row).
    pub(in crate::views::plan) menu_row: Option<String>,
    /// Rows opened to all there is to know about the task.
    pub(super) open: HashSet<String>,
    /// Whether a group is folded, where the person chose (`groups.rs` says how the others start).
    pub(super) folds: HashMap<String, bool>,
    /// The section of the plan it shows; `None` shows every task.
    pub(super) only: Option<Section>,
    /// The tasks that changed since the person read the plan.
    pub(in crate::views::plan) marks: Marks,
    _subs: Vec<Subscription>,
    _kept: Subscription,
}

impl EventEmitter<TableEvent> for TaskTable {}

impl std::fmt::Debug for TaskTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TaskTable")
            .field("rows", &self.rows.len())
            .field("editing", &self.editing)
            .finish_non_exhaustive()
    }
}

impl TaskTable {
    pub fn new(plan: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| InputState::new(window, cx));
        let add = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!(
                "加一个任务：写标题，回车",
                "Add a task: type a title, Enter"
            ))
        });
        let subs = vec![
            cx.subscribe_in(&editor, window, |t, input, ev: &InputEvent, window, cx| {
                if sends(ev, input, window, cx) {
                    t.commit(window, cx);
                    t.leave(window, cx);
                }
            }),
            cx.observe(&editor, |t, _, cx| t.keep_cell(cx)),
            cx.subscribe_in(&add, window, |t, s, ev: &InputEvent, window, cx| {
                if sends(ev, s, window, cx) {
                    let text = s.read(cx).value().to_string();
                    // On the page of a part, a new task belongs to it.
                    let part = match &t.only {
                        Some(Section::Part(id)) => t.data.node(id),
                        _ => None,
                    };
                    let new = match part {
                        Some(part) => split(part, &text),
                        None => add_top(&t.data, &text),
                    };
                    if let Some(a) = new {
                        let typed = Typed { target: None, text };
                        cx.emit(TableEvent::Typed(a.into(), typed));
                        s.update(cx, |s, cx| s.set_value("", window, cx));
                    }
                }
            }),
        ];
        let kept = kept::keep(format!("plan {plan} new task"), &add, window, cx);
        let kept_as = format!("plan {plan} cell");
        let resume = kept::get::<String>(&kept_as, cx);
        let resume: Option<Cell> = resume.and_then(|t| serde_json::from_str(&t).ok());
        if let Some(cell) = &resume {
            editor.update(cx, |s, cx| s.set_value(cell.text.clone(), window, cx));
        }
        Self {
            data: PlanData::default(),
            rows: Vec::new(),
            editing: None,
            editor,
            before: String::new(),
            resume,
            kept_as,
            add,
            add_ends: Rc::default(),
            top: Rc::default(),
            starts: Rc::default(),
            grown: false,
            menu_row: None,
            open: HashSet::new(),
            folds: HashMap::new(),
            only: None,
            marks: Marks::default(),
            _subs: subs,
            _kept: kept,
        }
    }

    /// The tree as last read. An edit in progress stays open unless its task is gone.
    pub fn set(&mut self, data: PlanData, cx: &mut Context<Self>) {
        let before = self.rows.len();
        self.rows = rows(&data);
        self.grown |= self.rows.len() > before;
        // Drawn again they may start elsewhere.
        self.starts.borrow_mut().clear();
        let was = std::mem::replace(&mut self.data, data);
        if let Some(target) = self.editing.take() {
            let text = self.editor.read(cx).value().to_string();
            let written = text != self.before && !text.trim().is_empty();
            let kept = keep_place(target, &was, &self.data, written.then_some(text.as_str()));
            self.editing = kept.target;
            if let Some(why) = kept.notice {
                cx.emit(TableEvent::Notice(why, true));
            }
            self.keep_cell(cx);
        }
        self.resume_cell(cx);
        cx.notify();
    }

    pub(in crate::views::plan) fn show_archiving(
        &mut self,
        now: HashSet<String>,
        cx: &mut Context<Self>,
    ) {
        self.data.archiving = now;
        cx.notify();
    }

    /// Keeps the cell being typed over, or drops what was kept once it is sent or closed.
    fn keep_cell(&self, cx: &mut Context<Self>) {
        // Not read yet: the editor already holds its words, but nothing is open.
        if self.resume.is_some() {
            return;
        }
        let text = self.editor.read(cx).value().to_string();
        match &self.editing {
            Some(target) if text != self.before => {
                let cell = Cell {
                    target: target.clone(),
                    text,
                    before: self.before.clone(),
                };
                if let Ok(cell) = serde_json::to_string(&cell) {
                    kept::put(&self.kept_as, cell, cx);
                }
            }
            _ => kept::forget(&self.kept_as, cx),
        }
    }

    /// Opens the kept cell again, once its task is there.
    fn resume_cell(&mut self, cx: &mut Context<Self>) {
        let data = &self.data;
        let Some(cell) = self
            .resume
            .take_if(|c| data.node(c.target.task()).is_some())
        else {
            return;
        };
        // The lines may have moved meanwhile: the words must not replace another one.
        let kept = keep_place(cell.target, data, data, Some(&cell.text));
        self.before = cell.before;
        self.editing = kept.target;
        if let Some(why) = kept.notice {
            cx.emit(TableEvent::Notice(why, true));
        }
    }

    /// Open the editor on `target` with `text`. A different edit still open is kept first, as a
    /// spreadsheet keeps a cell when another is clicked.
    pub(super) fn start(
        &mut self,
        target: Target,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing.as_ref().is_some_and(|t| *t != target) {
            self.commit(window, cx);
        }
        self.resume = None;
        if let Target::Child(id) = &target {
            self.unfold(id);
        }
        self.editing = Some(target);
        text.clone_into(&mut self.before);
        self.editor.update(cx, |s, cx| {
            s.set_value(text.to_owned(), window, cx);
            s.focus(window, cx);
            // Typing replaces the cell, as in a spreadsheet; an arrow key keeps it instead.
            s.select_all(window, cx);
        });
        cx.notify();
    }

    /// Whether rows came above the box that adds a task while the person types in it: they push it
    /// out of the window, and the next title was typed unseen (12/23).
    pub(in crate::views::plan) fn pushed_add(&mut self, window: &Window, cx: &App) -> bool {
        std::mem::take(&mut self.grown) && self.add.read(cx).focus_handle(cx).is_focused(window)
    }

    pub(in crate::views::plan) fn add_ends(&self) -> Pixels {
        self.add_ends.get()
    }

    /// A cell changed and not kept yet, or a new task's title not added yet.
    pub(in crate::views::plan) fn unsent(&self, cx: &App) -> bool {
        self.unsent_text(cx).is_some()
    }

    /// The words of such a cell, or of the new task's title.
    pub(in crate::views::plan) fn unsent_text(&self, cx: &App) -> Option<String> {
        let cell = self.editor.read(cx).value();
        if self.editing.is_some() && cell.as_ref() != self.before {
            return Some(cell.to_string());
        }
        let title = self.add.read(cx).value();
        (!title.trim().is_empty()).then(|| title.to_string())
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.editing.take() else {
            return;
        };
        let text = self.editor.read(cx).value().to_string();
        let node = |id: &str| self.data.node(id).cloned();
        let edit = match &target {
            // Nothing typed: sending it would undo what the cell was changed to meanwhile.
            _ if text == self.before => None,
            Target::Title(id) => node(id).and_then(|n| rename(&n, &text)),
            Target::Line(id, i, _) => node(id).and_then(|n| edit_line(&n, *i, &text)),
            Target::NewLine(id) => node(id).and_then(|n| add_line(&n, &text)),
            Target::After(id) => node(id).and_then(|n| add_after(&self.data, &n, &text)),
            Target::Child(id) => node(id).and_then(|n| split(&n, &text)),
        };
        if let Some(a) = edit {
            let typed = Typed {
                target: Some(target),
                text,
            };
            cx.emit(TableEvent::Typed(a.into(), typed));
        }
        self.editor.update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
    }

    /// Opens the box `typed` came from with its words again. Not when the person has gone on to
    /// type something else there, or its task is gone.
    pub(in crate::views::plan) fn put_back(
        &mut self,
        typed: Typed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(target) = typed.target else {
            let free = self.add.read(cx).value().trim().is_empty();
            if free {
                self.add
                    .update(cx, |s, cx| s.set_value(typed.text, window, cx));
            }
            return free;
        };
        if self.editing.is_some() || self.data.node(target.task()).is_none() {
            return false;
        }
        self.start(target, &typed.text, window, cx);
        // Not what the cell holds: the words still count as not kept.
        self.before.clear();
        true
    }

    /// A cell closed by a key takes the keyboard with it: ⌘↵ did nothing then (12/23). One closed
    /// by a click elsewhere has lost it already.
    fn leave(&self, window: &Window, cx: &mut Context<Self>) {
        if self.editing.is_none() && self.editor.read(cx).focus_handle(cx).is_focused(window) {
            cx.emit(TableEvent::Left);
        }
    }

    fn cancel(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" && self.editing.is_some() {
            cx.stop_propagation();
            self.editing = None;
            self.leave(window, cx);
            self.keep_cell(cx);
            cx.notify();
        }
    }

    /// The editor, where a cell's text was.
    pub(super) fn editor(&self) -> impl IntoElement {
        Input::new(&self.editor).id("table-editor").small()
    }

    /// Whether a row is open. An editor in it keeps it open.
    pub(super) fn shows_lines(&self, id: &str) -> bool {
        let edited = match &self.editing {
            Some(Target::Line(t, ..) | Target::NewLine(t)) => t == id,
            _ => false,
        };
        edited || self.open.contains(id) || self.alone(id)
    }
}

impl TaskTable {
    /// The rows, each group in a frame around its tasks. The flag asks for a heading above a row.
    fn nested(
        &self,
        rows: &[(bool, TaskRow)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let mut rest = rows;
        while let Some(((own, r), after)) = rest.split_first() {
            rest = after;
            if *own {
                out.push(
                    div()
                        .px_2()
                        .pt_4()
                        .text_base()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .child(t!("其他", "Other tasks"))
                        .into_any_element(),
                );
            }
            let row = self.row(r, cx);
            if r.leaf || self.heads(r) {
                out.push(row);
                out.extend(self.band(r, window, cx));
                continue;
            }
            let n = after.iter().take_while(|(_, x)| x.depth > r.depth).count();
            let (tasks, others) = after.split_at(n);
            rest = others;
            let tasks = self.nested(tasks, window, cx);
            out.push(self.framed(r, row, tasks, cx));
        }
        out
    }
}

impl Render for TaskTable {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = Tone::Muted.hsla(cx);
        let (top, ends) = (Rc::clone(&self.top), Rc::clone(&self.add_ends));
        let rows: Vec<(bool, TaskRow)> = self
            .rows
            .clone()
            .into_iter()
            .scan(0, |above, r| {
                // Without a heading, a task after a group read as one more of that group.
                let before = std::mem::replace(above, r.depth);
                let own = r.depth == 0 && r.leaf && before > 0 && self.only.is_none();
                Some((own, r))
            })
            .filter(|(_, r)| !self.hidden(r))
            .collect();
        let rows = self.nested(&rows, window, cx);
        // A title typed there would turn the only task on the page into a group.
        let alone = matches!(&self.only, Some(Section::Part(id)) if self.alone(id));
        v_flex()
            .id("plan-table")
            .test_support()
            .aria_label(t!("任务表", "Task table"))
            .on_key_down(cx.listener(Self::cancel))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|t, _, _, cx| {
                    if t.menu_row.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .w_full()
            .gap_1()
            .relative()
            .child(
                canvas(move |b, _, _| top.set(b.top()), |_, (), _, _| ())
                    .absolute()
                    .size_full(),
            )
            .children(rows)
            .children((!alone).then(|| {
                div()
                    .relative()
                    .pt_2()
                    .w(px(NUMBER_W + TITLE_W + 200.))
                    .max_w_full()
                    .child(
                        canvas(move |b, _, _| ends.set(b.bottom()), |_, (), _, _| ())
                            .absolute()
                            .size_full(),
                    )
                    .child(Input::new(&self.add).id("table-add").small())
            }))
            .child(div().text_xs().text_color(muted).child(t!(
                "点标题直接改 · 拖 ⠿ 换位置 · 拖 ⇢ 到另一行：等它做完 · 右键更多",
                "Click a title to edit · drag ⠿ to move · drag ⇢ onto a row: wait for it · right-click for more"
            )))
    }
}

/// Room for a number: one like 3.1.1.2.1 needs more than 3.1.
pub(super) fn number_w(depth: usize) -> f32 {
    let further = u16::try_from(depth.saturating_sub(2)).unwrap_or(u16::MAX);
    NUMBER_W + 14. * f32::from(further)
}
