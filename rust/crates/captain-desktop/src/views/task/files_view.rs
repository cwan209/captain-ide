//! The files a task made ([`super::files`]), at the top of its detail: a click opens one the way
//! the person would look at it, and Finder is one more click away.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use captain_client::{CallOptions, Env};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Entity, ObjectFit, SharedString, Task,
    TestSupportExt as _, Window, div, img, rems,
};

use serde_json::{Value, json};

use super::editor::Dir;
use super::files::{self, File, SHOWN};
use crate::store::Store;
use crate::store::model::unix_seconds;
use crate::ui::open_path;
use crate::ui::parts;
use crate::ui::paths::Made;
use crate::ui::tone::Tone;
use crate::views::sidebar::menu::Say;
use crate::{t, tf};

/// Between two reads: news comes in bursts, and in a repository each read runs git.
const PAUSE: Duration = Duration::from_secs(2);

pub struct FilesPanel {
    store: Entity<Store>,
    task: String,
    /// Where `files` are.
    dir: PathBuf,
    files: Vec<File>,
    /// The web page among them to show as the result.
    page: Option<PathBuf>,
    all: bool,
    /// The task and run news the files were read at.
    read_at: Option<u64>,
    /// The read under way; news meanwhile starts one more after it.
    reading: Option<Task<()>>,
    /// The page with this list is not on screen: nothing is read until it is back.
    resting: bool,
    say: Option<Say>,
    /// Among what the task made, on the result page: with the pictures, and no title of its own.
    boxed: bool,
}

impl std::fmt::Debug for FilesPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FilesPanel")
            .field("task", &self.task)
            .field("files", &self.files.len())
            .finish_non_exhaustive()
    }
}

impl FilesPanel {
    #[must_use]
    pub fn new(store: Entity<Store>, say: Option<Say>) -> Self {
        Self {
            store,
            task: String::new(),
            dir: PathBuf::new(),
            files: Vec::new(),
            page: None,
            all: false,
            read_at: None,
            reading: None,
            resting: false,
            say,
            boxed: false,
        }
    }

    #[must_use]
    pub fn boxed(store: Entity<Store>, say: Say) -> Self {
        Self {
            boxed: true,
            ..Self::new(store, Some(say))
        }
    }

    /// The page went away: the next [`Self::follow`] reads what it missed.
    pub fn rest(&mut self) {
        self.resting = true;
    }

    /// Shows `task`'s files, read again whenever a task or run changed: nothing says that a file
    /// was written, but the agent that wrote it goes on to do something.
    pub fn follow(&mut self, task: &str, cx: &mut Context<Self>) {
        self.resting = false;
        if self.task != task {
            task.clone_into(&mut self.task);
            self.files.clear();
            self.page = None;
            self.all = false;
            self.read_at = None;
            self.reading = None;
            cx.notify();
        }
        let data = self.store.read(cx).data();
        let news = data.news("task") + data.news("run");
        if self.reading.is_some() || self.read_at == Some(news) {
            return;
        }
        self.read_at = Some(news);
        let Some(root) = data.node(data.root_of(task)) else {
            return;
        };
        let plain = root.no_repo;
        let started = root.created_at.as_deref().and_then(unix_seconds);
        let list = if plain {
            files::tree_call(task)
        } else {
            files::diff_call(task)
        };
        let dir = files::dir_call(task);
        // The tasks beside this one: neither under it nor above it.
        let beside: HashSet<String> = data
            .nodes
            .iter()
            .filter(|_| plain && root.id != task)
            .map(|n| &n.id)
            .filter(|id| !data.is_under(id, task) && !data.is_under(task, id))
            .cloned()
            .collect();
        let of_tree = (!beside.is_empty()).then(|| json!({ "rootId": root.id }));
        let boxed = self.boxed;
        let store = self.store.read(cx);
        let opts = CallOptions::default();
        let list = store.call(list.method, &list.params, &opts, cx);
        let dir = store.call(dir.method, &dir.params, &opts, cx);
        let of_tree = of_tree.map(|p| store.call("artifact.list", &p, &opts, cx));
        self.reading = Some(cx.spawn(async move |this, cx| {
            // No folder before the task first runs: that is no files, not an error.
            let (list, dir) = (list.await, dir.await);
            let of_tree = match of_tree {
                Some(listed) => listed.await.unwrap_or_default(),
                None => Value::Null,
            };
            let found = match (list, dir.map(serde_json::from_value::<Dir>)) {
                (Ok(list), Ok(Ok(dir))) => {
                    cx.background_spawn(async move {
                        let dir = PathBuf::from(dir.path);
                        let files = if plain {
                            let since = started.filter(|_| !in_captain_home(&dir));
                            let theirs = files::of_others(&of_tree, &dir, |t| beside.contains(t));
                            let mut names = files::names(&list);
                            names.retain(|n| !theirs.contains(Path::new(n)));
                            files::read(&dir, names, since)
                        } else {
                            let mut names = files::documents(&list);
                            if boxed {
                                names.extend(files::pictures(&list));
                            }
                            files::read(&dir, names, None)
                        };
                        let page = files::page(&dir, &files);
                        (dir, files, page)
                    })
                    .await
                }
                _ => <(PathBuf, Vec<File>, Option<PathBuf>)>::default(),
            };
            let _ = this.update(cx, |this, cx| {
                if (&this.dir, &this.files, &this.page) != (&found.0, &found.1, &found.2) {
                    (this.dir, this.files, this.page) = found;
                    cx.notify();
                }
            });
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                if !this.resting {
                    let task = this.task.clone();
                    this.follow(&task, cx);
                }
            });
        }));
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The task's folder, empty until it is known.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    #[must_use]
    pub fn page(&self) -> Option<&Path> {
        self.page.as_deref()
    }

    /// Whether the file `made` names is in this list.
    #[must_use]
    pub fn lists(&self, made: &Made) -> bool {
        let path = Path::new(&made.path);
        let here = match path.strip_prefix(&self.dir) {
            Ok(inside) => inside,
            Err(_) if path.is_relative() && made.task_id == self.task => path,
            Err(_) => return false,
        };
        self.files.iter().any(|f| Path::new(&f.path) == here)
    }

    fn made(&self, f: &File) -> Made {
        Made {
            path: f.path.clone(),
            task_id: self.task.clone(),
        }
    }

    fn row(&self, i: usize, f: &File, now: i64, cx: &mut Context<Self>) -> AnyElement {
        let name = f.name().0.to_owned();
        let made = self.made(f);
        let this = cx.entity();
        let act = |reveal: bool| {
            let (made, this) = (made.clone(), this.clone());
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| this.open(&made, reveal, cx));
            }
        };
        let name = div()
            .id(SharedString::from(format!("task-file-{i}")))
            .test_support()
            .aria_label(SharedString::from(f.path.clone()))
            .min_w_0()
            .truncate()
            .text_sm()
            .text_color(Tone::Text.hsla(cx))
            .cursor_pointer()
            .hover(gpui_kit::Styled::underline)
            .tooltip(parts::whole(f.path.clone()))
            .on_click(act(false))
            .child(name);
        let note = div()
            .min_w_0()
            .truncate()
            .text_xs()
            .text_color(Tone::Muted.hsla(cx))
            .child(f.note(now));
        let finder = SharedString::from(format!("task-file-finder-{i}"));
        if self.boxed {
            let open = SharedString::from(format!("task-file-open-{i}"));
            return h_flex()
                .gap_2()
                .child(name.flex_shrink_0().max_w(gpui_kit::relative(0.6)))
                .child(note.flex_1())
                .child(
                    parts::secondary(open, t!("打开", "Open"), cx)
                        .xsmall()
                        .on_click(act(false)),
                )
                .child(
                    parts::quiet(finder, "Finder")
                        .xsmall()
                        .tooltip(t!("在 Finder 里显示", "Show in Finder"))
                        .on_click(act(true)),
                )
                .into_any_element();
        }
        if i > 0 {
            return h_flex()
                .gap_2()
                .px_2()
                .child(name.flex_shrink_0().max_w(gpui_kit::relative(0.6)))
                .child(note.flex_1())
                .child(
                    parts::quiet(finder, "Finder")
                        .xsmall()
                        .tooltip(t!("在 Finder 里显示", "Show in Finder"))
                        .on_click(act(true)),
                )
                .into_any_element();
        }
        // The first is most likely the one the person came for: it says what a click does.
        v_flex()
            .gap_1()
            .px_2()
            .py_1p5()
            .rounded_md()
            .bg(Tone::Surface.hsla(cx).opacity(0.6))
            .child(name.font_weight(gpui_kit::FontWeight::SEMIBOLD))
            .child(note)
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .child(
                        parts::primary("task-file-open", t!("打开", "Open"))
                            .xsmall()
                            .on_click(act(false)),
                    )
                    .child(
                        parts::secondary(finder, t!("在 Finder 里显示", "Show in Finder"), cx)
                            .xsmall()
                            .on_click(act(true)),
                    ),
            )
            .into_any_element()
    }

    fn picture(&self, i: usize, f: &File, cx: &mut Context<Self>) -> AnyElement {
        let (made, this) = (self.made(f), cx.entity());
        div()
            .id(SharedString::from(format!("task-picture-{i}")))
            .test_support()
            .aria_label(SharedString::from(f.path.clone()))
            .w(rems(9.5))
            .h(rems(6.))
            .rounded_md()
            .border_1()
            .border_color(Tone::Border.hsla(cx))
            .overflow_hidden()
            .cursor_pointer()
            .tooltip(parts::whole(f.path.clone()))
            .on_click(move |_, _, cx| this.update(cx, |t, cx| t.open(&made, false, cx)))
            .child(
                img(self.dir.join(&f.path))
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            )
            .into_any_element()
    }

    fn open(&mut self, made: &Made, reveal: bool, cx: &mut Context<Self>) {
        let done = if reveal {
            open_path::reveal_made(made, cx)
        } else {
            open_path::open_made(made, cx)
        };
        let say = self.say.clone();
        cx.spawn(async move |_, cx| {
            if let (Some((text, tone)), Some(say)) = (done.await, say) {
                cx.update(|cx| say(text, tone == Tone::Failed, cx));
            }
        })
        .detach();
    }
}

/// Captain makes a folder for a task without a repository, unless the person named one of theirs.
fn in_captain_home(dir: &std::path::Path) -> bool {
    let home = Env::from_process().captain_home();
    let real = |p: &std::path::Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
    real(dir).starts_with(real(&home))
}

impl Render for FilesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let col = v_flex().id("task-files").gap_1p5();
        if self.files.is_empty() {
            return col;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|d| i64::try_from(d.as_secs()).ok())
            .unwrap_or_default();
        let files = self.files.iter().enumerate();
        let (pictures, files): (Vec<_>, Vec<_>) =
            files.partition(|(_, f)| self.boxed && files::is_picture(&f.path));
        let most = if self.all { usize::MAX } else { SHOWN };
        let left = pictures.len().saturating_sub(most) + files.len().saturating_sub(most);
        let rows = files.into_iter().take(most);
        let rows: Vec<_> = rows.map(|(i, f)| self.row(i, f, now, cx)).collect();
        let pictures = pictures.into_iter().take(most);
        let pictures: Vec<_> = pictures.map(|(i, f)| self.picture(i, f, cx)).collect();
        col.when(!self.boxed, |c| {
            c.child(
                div()
                    .text_xs()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(Tone::Muted.hsla(cx))
                    .child(t!("做出来的文件", "Files it made")),
            )
        })
        .children(rows)
        .when(!pictures.is_empty(), |c| {
            c.child(h_flex().flex_wrap().gap_2().children(pictures))
        })
        .when(left > 0, |c| {
            c.child(
                parts::quiet("task-files-more", tf!("还有 {left} 个", "{left} more"))
                    .xsmall()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.all = true;
                        cx.notify();
                    })),
            )
        })
    }
}
