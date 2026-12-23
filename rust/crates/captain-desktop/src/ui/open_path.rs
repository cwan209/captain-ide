//! Opens what a click on text means (`ui::paths`): an address in the browser, a file in the
//! person's editor (`captain_client::editor`), at its line and in its project's window.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use captain_client::editor::{self, Target as Code};
use captain_client::{CallOptions, Env};
use gpui_kit::{App, AppContext as _, Global, Task};
use serde_json::json;

use super::launch::{Job, Launcher, launcher};
use super::paths::{Found, Made, PathRef, Target, path, resolve};
use super::tone::Tone;
use crate::app::nav;
use crate::views::problem;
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

/// Opens it; resolves to the notice to show, none for an address (the browser comes up).
pub fn open(target: Target, roots: Vec<PathBuf>, cx: &App) -> Task<Option<(String, Tone)>> {
    let refs = match target {
        Target::Url(url) => {
            cx.open_url(&url);
            return Task::ready(None);
        }
        Target::File(refs) => refs,
    };
    let with = cx.try_global::<OpenWith>().map(|o| Arc::clone(&o.0));
    let launcher = launcher(cx);
    cx.background_spawn(async move {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        Some(match resolve(&refs, &roots, home.as_deref()) {
            Some(found) => with.map_or_else(|| in_editor(&found, &launcher), |with| with(&found)),
            None => (missing(&refs), Tone::NeedsYou),
        })
    })
}

/// Opens a file in the person's editor, whatever else could show it.
pub fn edit(file: &Path, cx: &App) -> Task<Option<(String, Tone)>> {
    let whole = PathRef {
        path: file.to_string_lossy().into_owned(),
        line: None,
    };
    open(Target::File(vec![whole]), Vec::new(), cx)
}

/// Opens what a task made. The path came from an agent, so only pages, PDFs and pictures go to the
/// app the system shows them with ([`shown_by_system`]); the default app of anything else may run it,
/// so it opens in the editor. A folder opens in Finder.
pub fn open_made(made: &Made, cx: &mut App) -> Task<Option<(String, Tone)>> {
    at_place(made, open_in, cx)
}

/// Shows what a task made in Finder.
pub fn reveal_made(made: &Made, cx: &mut App) -> Task<Option<(String, Tone)>> {
    at_place(made, reveal_in, cx)
}

/// What to do with a name, once the folder it starts in is known.
type InPlace = fn(&str, Option<PathBuf>, &App) -> Task<Option<(String, Tone)>>;

fn at_place(made: &Made, act: InPlace, cx: &mut App) -> Task<Option<(String, Tone)>> {
    if made.path.starts_with(['/', '~']) {
        return act(&made.path, None, cx);
    }
    // Only the daemon knows where the task works, or worked before its worktree was cleaned up.
    let params = json!({"taskId": made.task_id});
    let asked = nav::store(cx).update(cx, |s, cx| {
        s.call("code.dir", &params, &CallOptions::default(), cx)
    });
    let name = made.path.clone();
    cx.spawn(
        async move |cx| match asked.await.map(serde_json::from_value) {
            Ok(Ok(Dir { path, .. })) => {
                let root = PathBuf::from(path);
                cx.update(|cx| act(&name, Some(root), cx)).await
            }
            Ok(Err(e)) => Some((format!("code.dir: {e}"), Tone::NeedsYou)),
            Err(e) => Some((
                tf!(
                    "打不开 {name}：{}",
                    "Can't open {name}: {}",
                    problem::reason(&e)
                ),
                Tone::NeedsYou,
            )),
        },
    )
}

/// A page, a PDF or a picture: the browser or Preview shows it and runs nothing on this machine. The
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
        return Task::ready(Some((said, Tone::NeedsYou)));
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
        cx.open_with_system(&page);
        return Task::ready(None);
    }
    let whole = PathRef {
        path: name.to_owned(),
        line: None,
    };
    // `test/out.log:12` when no file has that very name.
    let refs = [Some(whole), path(name)].into_iter().flatten().collect();
    open(Target::File(refs), root.into_iter().collect(), cx)
}

fn missing(refs: &[PathRef]) -> String {
    let path = refs.first().map_or("", |r| r.path.as_str());
    tf!("找不到文件 {path}", "No such file: {path}")
}

fn in_editor(found: &Found, launcher: &Launcher) -> (String, Tone) {
    let file = found.file.display();
    let Some(ed) = editor::for_env(&Env::from_process()) else {
        return (no_editor(&file.to_string()), Tone::NeedsYou);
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
            Tone::NeedsYou,
        ),
    }
}
