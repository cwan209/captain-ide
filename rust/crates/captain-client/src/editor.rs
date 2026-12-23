//! Which editor or IDE opens a task's code, and the command that opens it (Luke 12/21). Shared by
//! `capi task open` and the desktop app; the daemon only says where the code is (`code.dir`).
//!
//! The choice, first that applies: `CAPTAIN_EDITOR`, then `editor` in `config.json`, then the first
//! known editor found on this Mac, then macOS `open` (a folder opens in Finder, a file in the
//! default text editor). A known editor is looked up on PATH and inside its app bundle: an app
//! started from the Dock gets a PATH without Homebrew's or the editor's own shell command.
//!
//! No shell anywhere: the program and every argument are separate, so a path is one argument.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// How an editor is told to jump to a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Goto {
    /// VS Code and its forks: `code <dir> -g <file>:<line>`.
    Flag,
    /// Zed, Sublime: `zed <dir> <file>:<line>`.
    Colon,
    /// `JetBrains` IDEs: `idea <dir> --line <n> <file>`.
    LineFlag,
    /// No line support: `<program> <dir> <file>`.
    None,
    /// macOS `open`: one path only, a file with `-t` (the default text editor).
    Open,
}

/// One editor this module knows: its command name, its app bundles, how it jumps to a line.
struct Known {
    name: &'static str,
    /// Display name, e.g. for "opened in Cursor".
    label: &'static str,
    /// The command inside each app bundle, relative to `/Applications` or `~/Applications`.
    bundles: &'static [&'static str],
    goto: Goto,
}

/// In auto-detect order: an editor someone installed on purpose (Cursor, Zed) before the VS Code
/// that many Macs also have.
const KNOWN: &[Known] = &[
    Known {
        name: "cursor",
        label: "Cursor",
        bundles: &["Cursor.app/Contents/Resources/app/bin/cursor"],
        goto: Goto::Flag,
    },
    Known {
        name: "windsurf",
        label: "Windsurf",
        bundles: &["Windsurf.app/Contents/Resources/app/bin/windsurf"],
        goto: Goto::Flag,
    },
    Known {
        name: "zed",
        label: "Zed",
        bundles: &["Zed.app/Contents/MacOS/cli"],
        goto: Goto::Colon,
    },
    Known {
        name: "code",
        label: "VS Code",
        bundles: &["Visual Studio Code.app/Contents/Resources/app/bin/code"],
        goto: Goto::Flag,
    },
    Known {
        name: "subl",
        label: "Sublime Text",
        bundles: &["Sublime Text.app/Contents/SharedSupport/bin/subl"],
        goto: Goto::Colon,
    },
    Known {
        name: "idea",
        label: "IntelliJ IDEA",
        bundles: &[
            "IntelliJ IDEA.app/Contents/MacOS/idea",
            "IntelliJ IDEA Ultimate.app/Contents/MacOS/idea",
            "IntelliJ IDEA CE.app/Contents/MacOS/idea",
        ],
        goto: Goto::LineFlag,
    },
    Known {
        name: "rustrover",
        label: "RustRover",
        bundles: &["RustRover.app/Contents/MacOS/rustrover"],
        goto: Goto::LineFlag,
    },
    Known {
        name: "webstorm",
        label: "WebStorm",
        bundles: &["WebStorm.app/Contents/MacOS/webstorm"],
        goto: Goto::LineFlag,
    },
    Known {
        name: "pycharm",
        label: "PyCharm",
        bundles: &[
            "PyCharm.app/Contents/MacOS/pycharm",
            "PyCharm CE.app/Contents/MacOS/pycharm",
        ],
        goto: Goto::LineFlag,
    },
];

/// Editors that draw in the terminal they are started from. Started from here they have none: they
/// end at once or wait unseen, and Captain said "opened in nano" (12/23).
const IN_A_TERMINAL: [&str; 7] = ["helix", "hx", "micro", "nano", "nvim", "vi", "vim"];

/// Where shell commands usually are; added to PATH because an app from the Dock has a short one.
const EXTRA_BIN: [&str; 3] = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"];

/// The editor that opens code here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Editor {
    pub program: PathBuf,
    /// For notices: "Cursor", or the program's file name for an editor this module doesn't know.
    pub label: String,
    pub goto: Goto,
    /// Found by auto-detect or the `open` fallback, not chosen in `editor`/`CAPTAIN_EDITOR`.
    pub detected: bool,
}

/// What the choice depends on, so tests decide what exists.
#[derive(Debug, Clone, Default)]
pub struct Lookup {
    /// `CAPTAIN_EDITOR`, else `editor` from config.json.
    pub chosen: Option<String>,
    pub path_var: Option<String>,
    pub home: Option<PathBuf>,
    pub macos: bool,
}

impl Lookup {
    /// From the process: `CAPTAIN_EDITOR`, then `config.json`'s `editor` in `captain_home`.
    #[must_use]
    pub fn from_env(env: &crate::Env) -> Self {
        let chosen = env
            .get("CAPTAIN_EDITOR")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| config_editor(&env.captain_home().join("config.json")));
        Self {
            chosen,
            path_var: env.get("PATH").map(str::to_owned),
            home: env.get("HOME").map(PathBuf::from),
            macos: cfg!(target_os = "macos"),
        }
    }
}

/// `editor` in config.json, if it is a non-empty string.
#[must_use]
pub fn config_editor(path: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    v.get("editor")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// The editor for this process's environment, looking at the real file system.
#[must_use]
pub fn for_env(env: &crate::Env) -> Option<Editor> {
    resolve(&Lookup::from_env(env), &|p: &Path| p.is_file())
}

/// The editor to use, or None when nothing fits (not macOS, nothing chosen or found).
/// `exists` says whether a program file is there (tests fake the file system).
#[must_use]
pub fn resolve(l: &Lookup, exists: &dyn Fn(&Path) -> bool) -> Option<Editor> {
    if let Some(chosen) = &l.chosen {
        return Some(chosen_editor(l, chosen, exists));
    }
    KNOWN
        .iter()
        .find_map(|k| find(l, k, exists).map(|p| known_editor(k, p, true)))
        .or_else(|| {
            l.macos.then(|| Editor {
                program: PathBuf::from("/usr/bin/open"),
                label: "open".to_owned(),
                goto: Goto::Open,
                detected: true,
            })
        })
}

fn chosen_editor(l: &Lookup, chosen: &str, exists: &dyn Fn(&Path) -> bool) -> Editor {
    if chosen == "open" {
        return Editor {
            program: PathBuf::from("/usr/bin/open"),
            label: "open".to_owned(),
            goto: Goto::Open,
            detected: false,
        };
    }
    let p = Path::new(chosen);
    let base = p.file_name().and_then(|s| s.to_str()).unwrap_or(chosen);
    let known = KNOWN.iter().find(|k| k.name == base);
    // A bare known name: find its command the same way auto-detect does.
    if p.components().count() == 1
        && let Some(k) = known
        && let Some(found) = find(l, k, exists)
    {
        return known_editor(k, found, false);
    }
    // Anything else runs as written: a path, or a command the system finds on PATH.
    let program = if p.components().count() == 1 {
        on_path(l, chosen, exists).unwrap_or_else(|| p.to_owned())
    } else {
        p.to_owned()
    };
    Editor {
        program,
        label: known.map_or_else(|| base.to_owned(), |k| k.label.to_owned()),
        goto: known.map_or(Goto::None, |k| k.goto),
        detected: false,
    }
}

fn known_editor(k: &Known, program: PathBuf, detected: bool) -> Editor {
    Editor {
        program,
        label: k.label.to_owned(),
        goto: k.goto,
        detected,
    }
}

fn find(l: &Lookup, k: &Known, exists: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    on_path(l, k.name, exists).or_else(|| {
        if !l.macos {
            return None;
        }
        let roots = std::iter::once(PathBuf::from("/Applications"))
            .chain(l.home.as_ref().map(|h| h.join("Applications")));
        roots
            .flat_map(|r| k.bundles.iter().map(move |b| r.join(b)))
            .find(|p| exists(p))
    })
}

fn on_path(l: &Lookup, name: &str, exists: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let dirs = l.path_var.as_deref().unwrap_or_default();
    std::env::split_paths(dirs)
        .chain(EXTRA_BIN.iter().map(PathBuf::from))
        .filter(|d| d.is_absolute())
        .map(|d| d.join(name))
        .find(|p| exists(p))
}

/// What to open: the task's directory, and optionally one file in it at a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub dir: PathBuf,
    /// Relative to `dir`.
    pub file: Option<String>,
    pub line: Option<u32>,
}

impl Editor {
    /// The arguments that open `t`. The folder comes first so the editor opens it as the project
    /// and the file inside that window.
    #[must_use]
    pub fn args(&self, t: &Target) -> Vec<String> {
        let dir = t.dir.to_string_lossy().into_owned();
        let Some(rel) = &t.file else {
            return vec![dir];
        };
        let mut args = self.file_args(&t.dir.join(rel), t.line);
        if self.goto != Goto::Open {
            args.insert(0, dir);
        }
        args
    }

    /// The arguments that open one file without a project folder: one that is in no project.
    #[must_use]
    pub fn file_args(&self, file: &Path, line: Option<u32>) -> Vec<String> {
        let file = file.to_string_lossy().into_owned();
        let at = |f: &str| line.map_or_else(|| f.to_owned(), |n| format!("{f}:{n}"));
        match (self.goto, line) {
            (Goto::Flag, _) => vec!["-g".into(), at(&file)],
            (Goto::Colon, _) => vec![at(&file)],
            (Goto::LineFlag, Some(n)) => vec!["--line".into(), n.to_string(), file],
            (Goto::LineFlag | Goto::None, _) => vec![file],
            (Goto::Open, _) => vec!["-t".into(), file],
        }
    }

    /// Whether it can jump to a line (so the caller can say it opened the file at the top).
    #[must_use]
    pub const fn jumps_to_line(&self) -> bool {
        matches!(self.goto, Goto::Flag | Goto::Colon | Goto::LineFlag)
    }

    /// Starts the editor and returns without waiting for it: an IDE's launcher may stay up as long
    /// as the IDE. A thread reaps it so the desktop app leaves no zombie.
    ///
    /// # Errors
    /// The program could not be started.
    pub fn launch(&self, t: &Target) -> std::io::Result<()> {
        self.start(&self.args(t))
    }

    /// [`Editor::launch`] for one file without a project folder.
    ///
    /// # Errors
    /// The program could not be started.
    pub fn launch_file(&self, file: &Path, line: Option<u32>) -> std::io::Result<()> {
        self.start(&self.file_args(file, line))
    }

    fn start(&self, args: &[String]) -> std::io::Result<()> {
        if IN_A_TERMINAL.contains(&self.label.as_str()) {
            return Err(std::io::Error::other(
                "it runs inside a terminal; choose an editor with its own window",
            ));
        }
        let mut child = Command::new(&self.program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests;
