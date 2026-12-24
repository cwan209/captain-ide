//! The code tab's second mode: every file of the task's version of the repository, in a tree or
//! found by name, and the open one in full with the task's changes in it. Reading only: comments
//! stay on the diff. [`super::view::CodeView`] owns it and tells it when the changes were listed.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::component::diff::{DiffFile, DiffLinePosition, DiffMode, DiffSide, DiffState};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, ScrollStrategy, SharedString, Subscription, UniformListScrollHandle, Window, div,
};
use serde_json::Value;

use super::editor_line::{same_line, same_place};
use super::grammars::with_languages;
use super::inner_draw::Inner;
use super::model::{
    Body, DiffResult, FileStatus, ReadResult, TreeResult, diff_call, parse, read_call, tree_call,
};
use super::patches::Patch;
use super::repo::{as_hunk, find, whole};
use super::tree::{FileTree, TreeRow};
use crate::app::nav;
use crate::t;
use crate::views::Call;
use crate::views::problem::reason;
use crate::views::task::editor::first_changed_line;
use captain_client::CallOptions;

#[path = "repo_draw.rs"]
mod draw;
#[path = "repo_inner.rs"]
mod inner;
#[path = "repo_jump.rs"]
mod jump;

use jump::{Goal, Link, Places, Spot, Trail};

/// The folders of the changed files start open up to this many: more would hide the tree's shape.
const OPEN_CHANGED: usize = 10;
/// Unchanged lines left over the first change when a file opens at it.
const LEAD: u32 = 3;
/// Rows the sticky header hides at the top of a scrolled file.
const HIDDEN: usize = 1;

struct File {
    path: String,
    /// What is drawn, as one hunk: the same text again changes nothing on screen.
    hunk: String,
    first_change: Option<u32>,
    /// The line the person went to, marked.
    went_to: Option<u32>,
    /// Why the changes are not marked, or not all of them.
    note: Option<SharedString>,
    state: Entity<DiffState>,
    /// The file as the diff it holds, if it is a patch.
    inner: Option<Inner>,
}

enum Shown {
    Nothing,
    Loading,
    File(File),
    Note(SharedString),
}

#[allow(missing_debug_implementations)] // holds entities
pub struct RepoView {
    task_id: String,
    pub(super) stacked: bool,
    files: Vec<String>,
    /// The daemon lists no more than this many files.
    cut: bool,
    listed: bool,
    error: Option<SharedString>,
    tree: FileTree,
    open: HashSet<String>,
    /// The tree's rows, or the found files while something is typed.
    rows: Rc<Vec<TreeRow>>,
    changed: HashMap<String, FileStatus>,
    /// Folders with a changed file somewhere in them.
    changed_dirs: HashSet<String>,
    filter: Option<(Entity<InputState>, Subscription)>,
    typed: String,
    selected: Option<String>,
    /// The open file, once it is no longer among the listed ones.
    gone: Option<String>,
    shown: Shown,
    held: inner::Held,
    scroll: UniformListScrollHandle,
    places: Option<Places>,
    places_scroll: UniformListScrollHandle,
    /// Searches asked for: only the last one's answer counts.
    looks: usize,
    trail: Trail,
    /// For that file only: one that can't be shown must not move the next one.
    goal: Option<(String, Goal)>,
    link: Option<Link>,
}

impl RepoView {
    /// `at`: the file open in the diff, opened here too.
    pub(super) fn new(
        task_id: &str,
        changes: Option<&DiffResult>,
        at: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            task_id: task_id.to_owned(),
            stacked: false,
            files: Vec::new(),
            cut: false,
            listed: false,
            error: None,
            tree: FileTree::default(),
            open: HashSet::new(),
            rows: Rc::default(),
            changed: HashMap::new(),
            changed_dirs: HashSet::new(),
            filter: None,
            typed: String::new(),
            selected: None,
            gone: None,
            shown: Shown::Nothing,
            held: inner::Held::Drawn,
            scroll: UniformListScrollHandle::new(),
            places: None,
            places_scroll: UniformListScrollHandle::new(),
            looks: 0,
            trail: Trail::default(),
            goal: None,
            link: None,
        };
        if let Some(d) = changes {
            this.mark(d);
        }
        if this.changed.len() <= OPEN_CHANGED {
            this.open.clone_from(&this.changed_dirs);
        }
        this.list(cx);
        if let Some(path) = at {
            this.show(path, cx);
        }
        this
    }

    fn send(
        call: &Call,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<Value, captain_protocol::CaptainError>, &mut Context<Self>)
        + 'static,
    ) {
        let store = nav::store(cx);
        let options = CallOptions::default();
        let task = store.read(cx).call(call.method, &call.params, &options, cx);
        cx.spawn(async move |this, cx| {
            let reply = task.await;
            let _ = this.update(cx, |this, cx| {
                done(this, reply, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn mark(&mut self, d: &DiffResult) {
        self.changed = d.files.iter().map(|f| (f.path.clone(), f.status)).collect();
        let dirs = self.changed.keys().flat_map(|p| FileTree::parents(p));
        self.changed_dirs = dirs.collect();
    }

    /// The task's changes were listed again: files may have come, gone or changed. `follow`: the
    /// open file too.
    pub(super) fn listed(&mut self, d: &DiffResult, follow: bool, cx: &mut Context<Self>) {
        self.mark(d);
        self.list(cx);
        if follow && let Some(path) = self.selected.clone() {
            self.read(path, cx);
        }
    }

    fn list(&mut self, cx: &mut Context<Self>) {
        Self::send(&tree_call(&self.task_id), cx, |this, reply, _| {
            match reply.and_then(|v| parse::<TreeResult>("code.tree", v)) {
                Ok(t) => {
                    this.error = None;
                    this.cut = t.truncated;
                    let mut files = t.files;
                    if this.cut {
                        // What the task changed is there to open, wherever the list ends.
                        let listed: HashSet<&String> = files.iter().collect();
                        let more = this.changed.keys().filter(|p| !listed.contains(p));
                        let mut more: Vec<String> = more.cloned().collect();
                        more.sort_unstable();
                        files.extend(more);
                    }
                    if !this.listed || files != this.files {
                        this.tree = FileTree::from_paths(&files);
                        this.files = files;
                        this.lay_out();
                    }
                    let selected = this.selected.clone();
                    this.gone = selected.filter(|p| !this.cut && !this.files.contains(p));
                    if !std::mem::replace(&mut this.listed, true) {
                        this.find_row();
                    }
                }
                // What was listed before is still worth reading.
                Err(e) if !this.listed => this.error = Some(reason(&e).into()),
                Err(_) => {}
            }
        });
    }

    fn lay_out(&mut self) {
        self.rows = Rc::new(if self.typed.trim().is_empty() {
            self.tree.rows(&self.open)
        } else {
            find(&self.files, &self.typed)
                .into_iter()
                .map(|path| TreeRow {
                    depth: 0,
                    name: path.to_owned(),
                    path: path.to_owned(),
                    is_dir: false,
                    open: false,
                })
                .collect()
        });
    }

    /// Brings the open file's row into view.
    fn find_row(&self) {
        let at = self
            .rows
            .iter()
            .position(|r| Some(&r.path) == self.selected.as_ref());
        if let Some(i) = at {
            self.scroll.scroll_to_item(i, ScrollStrategy::Center);
        }
    }

    pub(super) fn open_path(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// Opens a file and its folders in the tree.
    pub(super) fn show(&mut self, path: String, cx: &mut Context<Self>) {
        self.open.extend(FileTree::parents(&path));
        self.lay_out();
        self.find_row();
        self.pick(path, cx);
    }

    fn pick(&mut self, path: String, cx: &mut Context<Self>) {
        if self.selected.as_ref() != Some(&path) {
            self.selected = Some(path.clone());
            self.shown = Shown::Loading;
        }
        self.read(path, cx);
        cx.notify();
    }

    /// The file's text, then its patch if the task changed it.
    fn read(&mut self, path: String, cx: &mut Context<Self>) {
        let call = read_call(&self.task_id, &path);
        Self::send(&call, cx, move |this, reply, cx| {
            if this.selected.as_ref() != Some(&path) {
                return;
            }
            let text = match reply.and_then(|v| parse::<ReadResult>("code.read", v)) {
                Ok(r) => match r.body() {
                    Body::Text(text) => text,
                    Body::Note(n) => {
                        this.shown = Shown::Note(n.into());
                        return;
                    }
                },
                // A file on screen stays there when reading it again fails.
                Err(_) if matches!(this.shown, Shown::File(_)) => return,
                Err(e) => {
                    this.shown = Shown::Note(reason(&e).into());
                    return;
                }
            };
            if !this.changed.contains_key(&path) {
                this.draw(path, &text, (false, None), cx);
                return;
            }
            let call = diff_call(&this.task_id, Some(&path));
            Self::send(&call, cx, move |this, reply, cx| {
                if this.selected.as_ref() == Some(&path) {
                    let got = reply.and_then(|v| parse::<DiffResult>("code.diff", v));
                    this.draw(path, &text, (true, got.ok().and_then(Patch::of)), cx);
                }
            });
        });
    }

    /// `diff`: whether the task changed the file, and how, unless that could not be read.
    fn draw(
        &mut self,
        path: String,
        text: &str,
        diff: (bool, Option<Patch>),
        cx: &mut Context<Self>,
    ) {
        let goal = self.goal.take().filter(|(p, _)| *p == path);
        let goal = goal.map(|(_, goal)| goal.settle(text));
        self.draw_file(path, text, diff, goal, cx);
        self.draw_inner(text, goal.map(|g| g.top), cx);
    }

    fn draw_file(
        &mut self,
        path: String,
        text: &str,
        (changed, diff): (bool, Option<Patch>),
        goal: Option<Spot>,
        cx: &mut Context<Self>,
    ) {
        let cut = diff.as_ref().is_some_and(|p| p.cut);
        // A new name or other rights, and an empty file: there is no line to mark.
        let no_lines = diff
            .as_ref()
            .is_some_and(|p| !p.cut && !p.text.lines().any(|l| l.starts_with("@@ ")));
        let marked = diff.and_then(|p| whole(text, &p.text)).and_then(|hunk| {
            let files = DiffFile::parse(&hunk).ok()?;
            Some((hunk, files))
        });
        let note = match &marked {
            Some(_) if cut => Some(t!(
                "这个文件的改动太长，只标出了前面一部分",
                "This file's changes are too long: only the first part is marked"
            )),
            None if no_lines && text.is_empty() => Some(t!("这个文件是空的", "This file is empty")),
            None if no_lines => Some(t!(
                "这个任务只改了文件的名字或权限，内容没变",
                "This task changed only the file's name or its permissions, not its text"
            )),
            None if changed => Some(t!(
                "这个任务改过这个文件，但这里标不出改了哪些行，请在“改动”里看",
                "This task changed this file, but the lines can't be marked here: see Changes"
            )),
            _ => None,
        };
        let first_change = marked.as_ref().and_then(|(h, _)| first_changed_line(h));
        let (hunk, files) = marked
            .unwrap_or_else(|| (as_hunk(text), vec![DiffFile::unchanged(path.clone(), text)]));
        let note = note.map(SharedString::from);
        if let Shown::File(f) = &mut self.shown
            && f.path == path
        {
            f.note = note;
            if let Some(goal) = goal {
                f.went_to = goal.marked;
            }
            if f.hunk == hunk {
                if let Some(to) = goal.map(|g| g.top) {
                    f.state
                        .update(cx, |s, cx| s.scroll_to_line(line(&path, to), cx));
                }
                return;
            }
            // New text under the person's eyes keeps its place, and the mark its line.
            if goal.is_none() {
                f.went_to = f.went_to.and_then(|n| same_line(&f.hunk, &hunk, n));
            }
            let top = f.state.read(cx).top_visible_line(DiffSide::Modified);
            let kept = top
                .and_then(|l| u32::try_from(l.line()).ok())
                .filter(|n| *n > 1)
                .and_then(|n| same_place(&f.hunk, &hunk, n, HIDDEN));
            let to = goal.map(|g| g.top).or(kept);
            f.state.update(cx, |s, cx| {
                s.set_files(with_languages(files), cx);
                if let Some(to) = to {
                    s.scroll_to_line(line(&path, to), cx);
                }
            });
            f.hunk = hunk;
            f.first_change = first_change;
            return;
        }
        let state = cx.new(|cx| {
            let mut s = DiffState::new(with_languages(files), cx)
                .with_mode(DiffMode::Unified)
                .with_context_lines(None);
            let first = || first_change.filter(|n| *n > LEAD * 2).map(|n| n - LEAD);
            if let Some(n) = goal.map(|g| g.top).or_else(first) {
                s.scroll_to_line(line(&path, n), cx);
            }
            s
        });
        self.shown = Shown::File(File {
            path,
            hunk,
            first_change,
            went_to: goal.and_then(|g| g.marked),
            note,
            state,
            inner: None,
        });
    }

    /// Lines or words are selected: new text would drop them.
    pub(super) fn has_selection(&self, cx: &App) -> bool {
        matches!(&self.shown, Shown::File(f) if {
            let s = f.drawn(self.held).map_or(&f.state, Inner::state).read(cx);
            s.selected_lines().is_some() || !s.selected_text(cx).is_empty()
        })
    }

    /// The open file and the line at the top of it, for the person's editor.
    pub(super) fn editor_target(&self, cx: &App) -> Option<(String, Option<u32>)> {
        let path = self.selected.clone()?;
        let at = match &self.shown {
            Shown::File(f) if let Some(inner) = f.drawn(self.held) => inner.line(cx),
            Shown::File(f) => {
                let s = f.state.read(cx);
                let picked = s
                    .selected_lines()
                    .filter(|r| r.side() == DiffSide::Modified)
                    .map(|r| r.start());
                picked
                    .or_else(|| Some(s.top_visible_line(DiffSide::Modified)?.line()))
                    .and_then(|n| u32::try_from(n).ok())
            }
            _ => None,
        };
        Some((path, at))
    }

    fn ensure_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.filter.is_some() {
            return;
        }
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("按名字找文件", "Find a file by name"))
        });
        let sub = cx.subscribe(&input, |this, input, ev: &InputEvent, cx| match ev {
            InputEvent::Change => {
                this.typed = input.read(cx).value().to_string();
                this.places = None;
                this.lay_out();
                if this.typed.is_empty() {
                    this.find_row();
                } else {
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } if !this.typed.trim().is_empty() => {
                if let Some(first) = this.rows.first().map(|r| r.path.clone()) {
                    this.click(first, false, cx);
                } else {
                    this.search_text(cx);
                }
            }
            _ => {}
        });
        self.filter = Some((input, sub));
    }

    fn click(&mut self, path: String, is_dir: bool, cx: &mut Context<Self>) {
        if is_dir {
            if !self.open.remove(&path) {
                // Those above too: a file that comes into one of them gives it a row of its own.
                self.open.extend(FileTree::parents(&path));
                self.open.insert(path);
            }
            self.lay_out();
            cx.notify();
        } else {
            // Its folders are open once the search is cleared.
            self.open.extend(FileTree::parents(&path));
            if self.selected.as_ref() != Some(&path) {
                self.leave(cx);
            }
            self.pick(path, cx);
        }
    }
}

fn line(path: &str, n: u32) -> DiffLinePosition {
    DiffLinePosition::new(path.to_owned(), DiffSide::Modified, n as usize)
}

impl Render for RepoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_filter(window, cx);
        div()
            .id("repo")
            .size_full()
            .flex()
            .when(self.stacked, Styled::flex_col)
            .child(self.files(cx))
            .child(self.detail(cx))
    }
}
