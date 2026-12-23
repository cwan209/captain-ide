//! Starting other programs in front of the person: their editor, `AirDrop`. Every such start goes
//! through the [`Launcher`] the app installs when it runs for real, so a test cannot open anything
//! on the machine it runs on. Addresses, Finder and default apps go through GPUI (`cx.open_url`,
//! `cx.reveal_path`, `cx.open_with_system`), whose test platform opens nothing.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use captain_client::editor::{Editor, Target};
use gpui_kit::{App, Global};

use crate::problems::airdrop;

/// What to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    /// A project folder, and maybe a file in it, in the person's editor.
    Code(Editor, Target),
    /// One file that is in no project, maybe at a line.
    File(Editor, PathBuf, Option<u32>),
    /// A text file in the system's text editor.
    Text(PathBuf),
    /// The `AirDrop` window for a file; returns when it closes.
    AirDrop(PathBuf),
    /// A notification, title and text, from a program that is not in a `.app`.
    Notification(String, String),
}

type LaunchFn = dyn Fn(&Job) -> Result<(), String> + Send + Sync;

/// What runs a [`Job`]: [`install`] puts the real one, a test its own.
#[derive(Clone, Default)]
#[allow(missing_debug_implementations)] // holds a closure
pub struct Launcher(Option<Arc<LaunchFn>>);

impl Global for Launcher {}

impl Launcher {
    pub fn new(run: impl Fn(&Job) -> Result<(), String> + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(run)))
    }

    /// Starts it. With no launcher installed nothing starts, and a debug build (every test) stops
    /// here: on Luke's Mac the desktop tests used to open real browser tabs (12/22).
    ///
    /// # Errors
    /// Why it did not start.
    pub fn run(&self, job: &Job) -> Result<(), String> {
        debug_assert!(
            self.0.is_some(),
            "a test tried to open a program for real: {job:?}. Set a `ui::launch::Launcher`."
        );
        self.0
            .as_ref()
            .map_or_else(|| Err("no launcher".to_owned()), |run| run(job))
    }
}

/// Lets this process open programs for real. Only the binaries' entry points call it.
pub fn install(cx: &mut App) {
    cx.set_global(real());
}

/// For `--notify`, which has no `App` where it needs one.
#[must_use]
pub fn real() -> Launcher {
    Launcher::new(for_real)
}

/// The installed one. Take it before going to the background, where there is no `App`.
#[must_use]
pub fn launcher(cx: &App) -> Launcher {
    cx.try_global::<Launcher>().cloned().unwrap_or_default()
}

fn for_real(job: &Job) -> Result<(), String> {
    match job {
        Job::Code(ed, at) => ed.launch(at).map_err(|e| e.to_string()),
        Job::File(ed, file, line) => ed.launch_file(file, *line).map_err(|e| e.to_string()),
        Job::Text(file) => text_editor(file),
        Job::AirDrop(file) => airdrop::open(file),
        Job::Notification(title, text) => notification(title, text),
    }
}

/// macOS `open -t`. No shell: the path is one argument.
fn text_editor(file: &Path) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("macOS only".to_owned());
    }
    let status = Command::new("open")
        .arg("-t")
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(status.to_string())
    }
}

fn notification(title: &str, text: &str) -> Result<(), String> {
    let status = Command::new("/usr/bin/osascript")
        .args(["-e", "on run said"])
        .args([
            "-e",
            "display notification (item 2 of said) with title (item 1 of said)",
        ])
        .args(["-e", "end run"])
        .args([title, text])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| status.to_string())
}
