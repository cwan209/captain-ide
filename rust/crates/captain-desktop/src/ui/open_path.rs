//! Opens what a click on text means (`ui::paths`): an address in the browser, a file in the
//! person's editor (`captain_client::editor`), at its line and in its project's window. A Markdown
//! file is a document: the app shows it itself (`views::reader`, Luke 12/22). On Home it shows any
//! text and picture, beside Captain's chat (Luke 12/23).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use captain_client::editor::{self, Target as Code};
use captain_client::{CallOptions, Env};
use captain_web::folder::is_page;
use gpui_kit::{App, AppContext as _, Global, Task};
use serde_json::json;

use super::diagram::page::PictureFile;
use super::launch::{Job, Launcher, launcher};
use super::paths::{Found, Made, PathRef, Target, folder, path, resolve};
use super::tone::Tone;
use crate::app::nav;
use crate::views::home::beside;
use crate::views::problem;
use crate::views::reader::file::is_readable;
use crate::views::task::editor::{Dir, no_editor, shown_name};
use crate::{t, tf};

/// What starts the editor, replaced in tests: they must not open one on the machine they run on.
#[allow(missing_debug_implementations)] // holds a closure
pub struct OpenWith(pub Arc<OpenFn>);

type OpenFn = dyn Fn(&Found) -> (String, Tone) + Send + Sync;

impl Global for OpenWith {}

/// The folder Captain works in, while it runs.
#[must_use]
pub fn captain_dir(cx: &App) -> Option<PathBuf> {
    let store = nav::store(cx);
    let runs = &store.read(cx).data().runs;
    let captain = |r: &&crate::store::model::Run| r.role == "captain" && r.ended_at.is_none();
    let dirs = runs.values().filter(captain).map(|r| PathBuf::from(&r.cwd));
    dirs.filter(|d| d.is_absolute()).min()
}

/// Where Captain's relative paths may start: its workspace, the repositories tasks use, then the
/// folders agents work in now.
#[must_use]
pub fn captain_roots(cx: &App) -> Vec<PathBuf> {
    let store = nav::store(cx);
    let d = store.read(cx).data();
    let live = |captain: bool| {
        let mut dirs: Vec<PathBuf> = d
            .runs
            .values()
            .filter(|r| (r.role == "captain") == captain && r.ended_at.is_none())
            .map(|r| PathBuf::from(&r.cwd))
            .collect();
        dirs.sort();
        dirs
    };
    let repos = d.nodes.iter().filter_map(|n| n.repo.as_ref());
    let mut roots: Vec<PathBuf> = Vec::new();
    for dir in live(true)
        .into_iter()
        .chain(repos.map(PathBuf::from))
        .chain(live(false))
    {
        if dir.is_absolute() && !roots.contains(&dir) {
            roots.push(dir);
        }
    }
    roots
}

/// What a click found on disk.
enum There {
    File {
        found: Found,
        readable: bool,
    },
    Folder(PathBuf),
    /// For the app the system shows it with ([`shown_by_system`]), or a picture for the app itself.
    Page(PathBuf, Option<PictureFile>),
}

/// Opens it; resolves to the notice to show, none for an address (the browser comes up), a folder
/// (Finder does) and for a file the app shows itself.
pub fn open(target: Target, roots: Vec<PathBuf>, cx: &App) -> Task<Option<(String, Tone)>> {
    open_as(target, roots, false, cx)
}

/// [`open`] for a link an agent wrote for the person to look at: a page, a PDF or a picture is shown
/// as one, where the editor showed its source. At a line, the source is meant.
pub fn look(target: Target, roots: Vec<PathBuf>, cx: &App) -> Task<Option<(String, Tone)>> {
    open_as(target, roots, true, cx)
}

fn open_as(
    target: Target,
    roots: Vec<PathBuf>,
    look: bool,
    cx: &App,
) -> Task<Option<(String, Tone)>> {
    let refs = match target {
        Target::Url(url) => {
            cx.open_url(&url);
            return Task::ready(None);
        }
        Target::File(refs) => refs,
    };
    let editor = Editor::of(cx);
    let found = cx.background_spawn(async move {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let Some(found) = resolve(&refs, &roots, home.as_deref()) else {
            return folder(&refs, &roots, home.as_deref())
                .map(There::Folder)
                .ok_or_else(|| missing(&refs));
        };
        if let Some(page) = shown_by_system(&found.file).filter(|_| look && found.line.is_none()) {
            let picture = PictureFile::read(&page);
            return Ok(There::Page(page, picture));
        }
        let readable = is_readable(&found.file);
        Ok(There::File { found, readable })
    });
    cx.spawn(async move |cx| match found.await {
        Ok(There::Folder(dir)) => {
            cx.update(|cx| cx.reveal_path(&dir));
            None
        }
        Ok(There::Page(page, picture)) => {
            cx.update(|cx| {
                if !(beside::show_picture(picture, cx) || shown_here(&page, cx)) {
                    cx.open_with_system(&page);
                }
            });
            None
        }
        Ok(There::File { found, readable }) => {
            if cx.update(|cx| beside::show(&found, readable, cx)) {
                return None;
            }
            let opened = cx.background_spawn(async move { editor.open(&found) });
            Some(opened.await)
        }
        Err(why) => Some((why, Tone::Failed)),
    })
}

/// Opens a file in the person's editor, whatever else could show it.
pub fn edit(file: PathBuf, line: Option<u32>, cx: &App) -> Task<Option<(String, Tone)>> {
    let editor = Editor::of(cx);
    let root = file.parent().map(Path::to_owned);
    let found = Found { root, file, line };
    cx.background_spawn(async move { Some(editor.open(&found)) })
}

/// The person's editor, or what a test put in its place.
struct Editor {
    with: Option<Arc<OpenFn>>,
    launcher: Launcher,
}

impl Editor {
    fn of(cx: &App) -> Self {
        Self {
            with: cx.try_global::<OpenWith>().map(|o| Arc::clone(&o.0)),
            launcher: launcher(cx),
        }
    }

    fn open(&self, found: &Found) -> (String, Tone) {
        self.with
            .as_ref()
            .map_or_else(|| in_editor(found, &self.launcher), |with| with(found))
    }
}

/// Opens what a task made. The path came from an agent, so only pages, PDFs and pictures go to the
/// app the system shows them with ([`shown_by_system`]); the default app of anything else may run it,
/// so [`open`] shows it in the app or in the editor. A folder opens in Finder.
pub fn open_made(made: &Made, cx: &mut App) -> Task<Option<(String, Tone)>> {
    at_place(made, open_in, cx)
}

/// Shows what a task made in Finder.
pub fn reveal_made(made: &Made, cx: &mut App) -> Task<Option<(String, Tone)>> {
    at_place(made, reveal_in, cx)
}

/// The file or folder a task made, for reading it here; none when it is gone.
pub fn find_made(made: &Made, cx: &mut App) -> Task<Result<Option<PathBuf>, String>> {
    let (name, root) = (made.path.clone(), root_of(made, cx));
    cx.background_spawn(async move {
        let root = root.await?;
        let full = root
            .as_ref()
            .map_or_else(|| (&name).into(), |r| r.join(&name));
        if full.is_dir() {
            return Ok(Some(full));
        }
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let roots: Vec<PathBuf> = root.into_iter().collect();
        Ok(resolve(&refs(&name), &roots, home.as_deref()).map(|f| f.file))
    })
}

/// What to do with a name, once the folder it starts in is known.
type InPlace = fn(&str, Option<PathBuf>, &App) -> Task<Option<(String, Tone)>>;

fn at_place(made: &Made, act: InPlace, cx: &mut App) -> Task<Option<(String, Tone)>> {
    let (name, root) = (made.path.clone(), root_of(made, cx));
    cx.spawn(async move |cx| match root.await {
        Ok(root) => cx.update(|cx| act(&name, root, cx)).await,
        Err(e) => Some((
            tf!("打不开 {name}：{e}", "Can't open {name}: {e}"),
            Tone::Failed,
        )),
    })
}

/// Where a relative path starts: only the daemon knows where the task works, or worked before its
/// worktree was cleaned up. None for a full path.
fn root_of(made: &Made, cx: &mut App) -> Task<Result<Option<PathBuf>, String>> {
    if made.path.starts_with(['/', '~']) {
        return Task::ready(Ok(None));
    }
    let params = json!({"taskId": made.task_id});
    let asked = nav::store(cx).update(cx, |s, cx| {
        s.call("code.dir", &params, &CallOptions::default(), cx)
    });
    cx.background_spawn(async move {
        match asked.await.map(serde_json::from_value) {
            Ok(Ok(Dir { path, .. })) => Ok(Some(PathBuf::from(path))),
            Ok(Err(e)) => Err(format!("code.dir: {e}")),
            Err(e) => Err(problem::reason(&e)),
        }
    })
}

/// A web page is shown in the app (Luke 12/25: no switch to the browser).
fn shown_here(file: &Path, cx: &mut App) -> bool {
    is_page(file) && beside::show_web(file.to_owned(), cx)
}

/// A page, a PDF or a picture: the app, the browser or Preview shows it and runs nothing on this machine. The
/// real file decides, not the name of a link to it.
fn shown_by_system(file: &Path) -> Option<PathBuf> {
    let real = file.canonicalize().ok()?;
    let kind = real.extension()?.to_string_lossy().to_ascii_lowercase();
    let shown = matches!(
        kind.as_str(),
        "html" | "htm" | "pdf" | "png" | "jpg" | "jpeg" | "gif" | "webp"
    );
    (shown && real.is_file()).then_some(real)
}

fn reveal_in(name: &str, root: Option<PathBuf>, cx: &App) -> Task<Option<(String, Tone)>> {
    let full = root.map_or_else(|| name.into(), |r| r.join(name));
    if !full.exists() {
        let said = tf!("找不到文件 {name}", "No such file: {name}");
        return Task::ready(Some((said, Tone::Failed)));
    }
    cx.reveal_path(&full);
    Task::ready(None)
}

fn open_in(name: &str, root: Option<PathBuf>, cx: &App) -> Task<Option<(String, Tone)>> {
    let full = root.as_ref().map_or_else(|| name.into(), |r| r.join(name));
    if full.is_dir() {
        cx.reveal_path(&full);
        return Task::ready(None);
    }
    if let Some(page) = shown_by_system(&full) {
        return cx.spawn(async move |cx| {
            cx.update(|cx| {
                if !shown_here(&page, cx) {
                    cx.open_with_system(&page);
                }
            });
            None
        });
    }
    open(Target::File(refs(name)), root.into_iter().collect(), cx)
}

/// The path as written, or `test/out.log:12` when no file has that very name.
fn refs(name: &str) -> Vec<PathRef> {
    let whole = PathRef {
        path: name.to_owned(),
        line: None,
    };
    [Some(whole), path(name)].into_iter().flatten().collect()
}

fn missing(refs: &[PathRef]) -> String {
    let path = refs.first().map_or("", |r| r.path.as_str());
    tf!("找不到文件 {path}", "No such file: {path}")
}

fn in_editor(found: &Found, launcher: &Launcher) -> (String, Tone) {
    let file = found.file.display();
    let Some(ed) = editor::for_env(&Env::from_process()) else {
        return (no_editor(&file.to_string()), Tone::Failed);
    };
    let in_root = found.root.as_ref().and_then(|root| {
        let rel = found.file.strip_prefix(root).ok()?;
        Some(Code {
            dir: root.clone(),
            file: Some(rel.to_string_lossy().into_owned()),
            line: found.line,
        })
    });
    let started = launcher.run(&match in_root {
        Some(code) => Job::Code(ed.clone(), code),
        None => Job::File(ed.clone(), found.file.clone(), found.line),
    });
    let label = shown_name(&ed.label);
    match started {
        Ok(()) => {
            let mut s = tf!("已在 {label} 打开 {file}", "Opened {file} in {label}");
            if found.line.is_some() && !ed.jumps_to_line() {
                s.push_str(t!("；它不支持跳到某一行", "; it can't jump to a line"));
            }
            (s, Tone::Muted)
        }
        Err(e) => (
            tf!(
                "{label} 启动不了（{e}）：在 config.json 里把 editor 设成装了的编辑器",
                "Could not start {label} ({e}): set editor in config.json to one you have"
            ),
            Tone::Failed,
        ),
    }
}
