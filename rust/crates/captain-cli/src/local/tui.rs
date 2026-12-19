//! `capi tui`: the mux (captain-mux) with Captain's panes in it (V2-RUST §4). The mux server owns
//! every pty and outlives the client: closing the terminal window detaches, and the next `capi tui`
//! comes back to the same panes. Panes are ordinary programs (`capi panel …`), so the TUI talks to
//! the daemon only through them.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use captain_client::Env;
use captain_mux::control::{
    LayoutSpec, PaneSpec, Reply, Request, Size, Target, WindowTarget, request,
};
use captain_mux::layout::Split;
use captain_protocol::{CaptainError, ErrorCode};

use crate::app::{Ctx, connect};
use crate::args::{GlobalOpts, usage};

pub const USAGE: &str = "capi tui   (^b d detaches; panes keep running)";

/// Hidden verb the TUI re-executes itself with to become the mux server.
const SERVER_ARG: &str = "--mux-server";

pub const SIDEBAR_COLS: u16 = 32;

pub fn run(args: &[String], ctx: &mut Ctx<'_>, _g: &GlobalOpts) -> Result<i32, CaptainError> {
    let socket = socket_path(&ctx.env);
    match args {
        [flag, path] if flag == SERVER_ARG => {
            let socket = Path::new(path);
            // Who to stop, by pid: tests and tools must not find the server by matching names.
            let pid_file = socket.with_file_name("server.pid");
            let _ = std::fs::write(&pid_file, std::process::id().to_string());
            let opts = captain_mux::server::Options {
                state: Some(socket.with_file_name("layout.json")),
                bindings: bindings(&current_exe()?),
                focus_names: focus_names(),
                home: Some("sidebar".into()),
            };
            let served = captain_mux::server::run_with(socket, &opts);
            let _ = std::fs::remove_file(&pid_file);
            served.map_err(|e| internal(&format!("{e:#}")))?;
            return Ok(0);
        }
        [] => {}
        _ => return Err(usage("capi tui takes no arguments").with_hint(USAGE)),
    }
    if ctx.env.get("CAPTAIN_MUX_SOCKET").is_some() {
        return Err(usage("already inside capi tui")
            .with_hint("switch windows with ^b 0–9 instead of starting another TUI"));
    }
    // Fail here, with the daemon's own message, rather than in every pane at once.
    connect(&ctx.env)?;
    let exe = current_exe()?;
    let fresh = list(&socket).is_err();
    if fresh {
        start_server(&exe, &socket)?;
    }
    respawn_restored(&exe, &socket);
    if fresh {
        // A saved layout may have left the keys in Captain's terminal, where arrows and ⏎ went to
        // Claude and the task list looked dead (Luke 12/19). A new server has no windows yet: the
        // home layout it makes focuses the sidebar, its first pane.
        let _ = request(
            &socket,
            &Request::Focus {
                target: Target::Tag("sidebar".into()),
            },
        );
    }
    let reason = captain_mux::client::attach(&socket, Vec::new(), Some(home_layout(&exe)))
        .map_err(|e| internal(&format!("{e:#}")))?;
    let _ = writeln!(ctx.out, "[capi tui: {reason}]");
    Ok(0)
}

/// The mux socket for this Captain home: one TUI session per daemon.
#[must_use]
pub fn socket_path(env: &Env) -> PathBuf {
    env.captain_home().join("mux").join("sock")
}

fn current_exe() -> Result<String, CaptainError> {
    std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| internal(&format!("cannot find the capi binary: {e}")))
}

fn internal(msg: &str) -> CaptainError {
    CaptainError::new(ErrorCode::Internal, format!("mux: {msg}"))
}

/// What the status bar calls the focused pane, with the key to the pane next to it.
#[must_use]
pub fn focus_names() -> Vec<(String, String)> {
    [
        ("sidebar", "任务列表 · ^b → Captain"),
        ("captain", "Captain · ^b ← 任务列表"),
        ("page:", "任务页 · ^b ↓ agent · Esc 主页"),
        ("agent:", "agent · ^b ↑ 任务页 · ⌥H 主页"),
    ]
    .into_iter()
    .map(|(t, n)| (t.to_owned(), n.to_owned()))
    .collect()
}

/// Captain's own prefix keys, on top of the mux's tmux-like ones: `^b c` makes a new main task
/// (a draft, as in the TS TUI; a plain shell is one `^b %` away), `^b h` lists archived tasks,
/// `^b k` manages connectors (#260), `^b B` opens the browser version at the current page (§9.5),
/// `^b a` goes to the next ask, `^b w` opens the wiki (§9.5).
#[must_use]
pub fn bindings(exe: &str) -> std::collections::BTreeMap<char, captain_mux::server::Binding> {
    let bind = |name: &str, word: &str| captain_mux::server::Binding {
        name: Some(name.to_owned()),
        bar_rank: 3,
        pane: PaneSpec {
            argv: vec![exe.to_owned(), "panel".to_owned(), word.to_owned()],
            ..PaneSpec::default()
        },
    };
    [
        ('c', bind("新主任务", "new")),
        ('h', bind("已归档", "archived")),
        ('k', bind("连接器", "connectors")),
        ('B', bind("网页版", "web")),
        // At 120 columns the status bar fits c, h, k and B with detach; ^b a and ^b w are the ones it drops.
        (
            'a',
            captain_mux::server::Binding {
                bar_rank: 2,
                ..bind("下一件等你", "next-ask")
            },
        ),
        (
            'w',
            captain_mux::server::Binding {
                bar_rank: 2,
                ..bind("Wiki", "wiki")
            },
        ),
    ]
    .into_iter()
    .collect()
}

/// Home window: the sidebar at a fixed width on the left, Captain's terminal on the right.
#[must_use]
pub fn home_layout(exe: &str) -> LayoutSpec {
    LayoutSpec::Split {
        dir: Split::Horizontal,
        size: Some(Size::Cells(SIDEBAR_COLS)),
        first: Box::new(LayoutSpec::Pane(panel(exe, &["sidebar"], "sidebar"))),
        second: Box::new(LayoutSpec::Pane(panel(exe, &["captain"], "captain"))),
    }
}

fn panel(exe: &str, words: &[&str], tag: &str) -> PaneSpec {
    let mut argv = vec![exe.to_string(), "panel".to_string()];
    argv.extend(words.iter().map(|a| (*a).to_string()));
    PaneSpec {
        argv,
        tag: Some(tag.to_string()),
        // ^b % on the 32-column sidebar would halve it; the mux splits a neighbour instead.
        no_split: (tag == "sidebar").then_some(true),
        ..PaneSpec::default()
    }
}

fn list(socket: &Path) -> Result<Reply, String> {
    match request(socket, &Request::List) {
        Ok(Ok(r)) => Ok(r),
        Ok(Err(e)) => Err(e.message),
        Err(e) => Err(e.to_string()),
    }
}

fn start_server(exe: &str, socket: &Path) -> Result<(), CaptainError> {
    if let Some(dir) = socket.parent() {
        std::fs::create_dir_all(dir).map_err(|e| internal(&e.to_string()))?;
    }
    let log = socket.with_extension("log");
    let err = std::fs::File::create(&log).map_err(|e| internal(&e.to_string()))?;
    let mut cmd = Command::new(exe);
    cmd.arg("tui")
        .arg(SERVER_ARG)
        .arg(socket)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(err));
    // Its own process group: Ctrl+C or a closed window in the user's terminal must not reach the
    // server, which holds every pane.
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    cmd.spawn().map_err(|e| internal(&e.to_string()))?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if list(socket).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Err(internal(&format!(
        "server did not start; see {}",
        log.display()
    )))
}

/// The program a pane tag stands for: the tags this TUI gives its own panels.
fn panel_for_tag(exe: &str, tag: &str) -> Option<PaneSpec> {
    match tag {
        "sidebar" | "captain" => Some(panel(exe, &[tag], tag)),
        _ => {
            if let Some(task) = tag.strip_prefix("page:") {
                return Some(page_panel(exe, task, None));
            }
            tag.strip_prefix("agent:")
                .map(|task| panel(exe, &["agent", task], tag))
        }
    }
}

/// After a restart the mux brings windows back with placeholder shells; put our panels back in
/// them. Panes the user opened themselves stay shells, which is what they were.
fn respawn_restored(exe: &str, socket: &Path) {
    let Ok(Reply::List { windows }) = list(socket) else {
        return;
    };
    for p in windows.iter().flat_map(|w| &w.panes).filter(|p| p.restored) {
        let Some(spec) = p.tag.as_deref().and_then(|t| panel_for_tag(exe, t)) else {
            continue;
        };
        // Best effort: a pane that cannot respawn keeps its shell, still usable.
        let _ = request(
            socket,
            &Request::Respawn {
                target: Target::Id(p.id),
                pane: spec,
            },
        );
    }
}

/// Height of the task page in a main task's window, above the agent pane: the terminal opens under
/// the selected task, full width, so it reads as the task unfolding (Luke 12/19).
pub const PAGE_PERCENT: u8 = 45;

fn page_tag(task: &str) -> String {
    format!("page:{task}")
}

fn page_panel(exe: &str, task: &str, select: Option<&str>) -> PaneSpec {
    let mut words = vec!["task", task];
    if let Some(s) = select {
        words.extend(["--select", s]);
    }
    panel(exe, &words, &page_tag(task))
}

/// A main task's window: its task page (tree, detail, plan, code) above its agent's terminal.
#[must_use]
pub fn task_layout(exe: &str, task: &str, select: Option<&str>) -> LayoutSpec {
    LayoutSpec::Split {
        dir: Split::Vertical,
        size: Some(Size::Percent(PAGE_PERCENT)),
        first: Box::new(LayoutSpec::Pane(page_panel(exe, task, select))),
        second: Box::new(LayoutSpec::Pane(panel(
            exe,
            &["agent", task],
            &format!("agent:{task}"),
        ))),
    }
}

fn send(socket: &Path, req: &Request) -> Result<Reply, String> {
    match request(socket, req) {
        Ok(Ok(r)) => Ok(r),
        Ok(Err(e)) => Err(e.message),
        Err(e) => Err(e.to_string()),
    }
}

/// The new-main-task form in a window of its own, as `^b c` opens it (the sidebar's 🆕).
pub fn open_new_task_window(socket: &Path) -> Result<(), String> {
    let exe = current_exe().map_err(|e| e.body.message)?;
    let Some((_, binding)) = bindings(&exe).into_iter().find(|(k, _)| *k == 'c') else {
        return Err("no ^b c binding".into());
    };
    send(
        socket,
        &Request::NewWindow {
            name: binding.name,
            tag: None,
            layout: LayoutSpec::Pane(binding.pane),
            select: Some(true),
        },
    )
    .map(|_| ())
}

/// Shows a main task's window, opening it the first time, with `select` selected on its page.
pub fn open_task_window(
    socket: &Path,
    task: &str,
    title: &str,
    select: Option<&str>,
) -> Result<(), String> {
    let tag = format!("task:{task}");
    let exe = current_exe().map_err(|e| e.body.message)?;
    match request(
        socket,
        &Request::SelectWindow {
            target: WindowTarget::Tag(tag.clone()),
        },
    ) {
        Ok(Ok(_)) => {
            let has_page = matches!(list(socket), Ok(Reply::List { windows }) if windows
                .iter()
                .flat_map(|w| &w.panes)
                .any(|p| p.tag.as_deref() == Some(page_tag(task).as_str())));
            if !has_page {
                // A window opened before the task page existed: put the page back in front.
                send(
                    socket,
                    &Request::Split {
                        target: Target::Tag(format!("agent:{task}")),
                        dir: Split::Vertical,
                        size: Some(Size::Percent(PAGE_PERCENT)),
                        before: true,
                        pane: page_panel(&exe, task, select),
                        focus: Some(true),
                    },
                )?;
            } else if select.is_some() {
                send(
                    socket,
                    &Request::Respawn {
                        target: Target::Tag(page_tag(task)),
                        pane: page_panel(&exe, task, select),
                    },
                )?;
                send(
                    socket,
                    &Request::Focus {
                        target: Target::Tag(page_tag(task)),
                    },
                )?;
            }
            return Ok(());
        }
        Ok(Err(_)) => {}
        Err(e) => return Err(e.to_string()),
    }
    send(
        socket,
        &Request::NewWindow {
            name: Some(window_name(title)),
            tag: Some(tag),
            layout: task_layout(&exe, task, select),
            select: Some(true),
        },
    )?;
    // The page has the keys first: arrows pick a node, the agent is one ^b → away.
    send(
        socket,
        &Request::Focus {
            target: Target::Tag(page_tag(task)),
        },
    )
    .map(|_| ())
}

/// Closes a main task's window once the task is deleted or archived: home comes up if the person
/// was looking at it, and the agent pane goes first. The caller, the page, then exits, which
/// closes the window (Luke 12/19: windows of deleted tasks stayed, saying "找不到任务").
pub fn close_task_window(socket: &Path, task: &str) {
    let tag = format!("task:{task}");
    let shown = matches!(list(socket), Ok(Reply::List { windows }) if windows
        .iter()
        .any(|w| w.active && w.tag.as_deref() == Some(tag.as_str())));
    if shown {
        let _ = request(
            socket,
            &Request::SelectWindow {
                target: WindowTarget::Index(0),
            },
        );
    }
    let _ = request(
        socket,
        &Request::Kill {
            target: Target::Tag(format!("agent:{task}")),
        },
    );
}

/// Moves the keyboard to the agent terminal of a main task's window.
/// Home (the sidebar's window): the task page's 🏠.
pub fn focus_home(socket: &Path) -> Result<(), String> {
    send(
        socket,
        &Request::Focus {
            target: Target::Tag("sidebar".into()),
        },
    )
    .map(|_| ())
}

pub fn focus_agent(socket: &Path, task: &str) -> Result<(), String> {
    send(
        socket,
        &Request::Focus {
            target: Target::Tag(format!("agent:{task}")),
        },
    )
    .map(|_| ())
}

/// Status-bar names stay short; titles can be whole sentences.
fn window_name(title: &str) -> String {
    const MAX: usize = 16;
    let mut out: String = title.chars().take(MAX).collect();
    if title.chars().count() > MAX {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_is_sidebar_then_captain() {
        let LayoutSpec::Split {
            dir,
            size,
            first,
            second,
        } = home_layout("/bin/capi")
        else {
            panic!("not a split");
        };
        assert_eq!(dir, Split::Horizontal);
        assert_eq!(size, Some(Size::Cells(SIDEBAR_COLS)));
        assert_eq!(
            *first,
            LayoutSpec::Pane(panel("/bin/capi", &["sidebar"], "sidebar"))
        );
        let LayoutSpec::Pane(p) = *second else {
            panic!("captain not a pane");
        };
        assert_eq!(p.argv, ["/bin/capi", "panel", "captain"]);
        assert_eq!(p.tag.as_deref(), Some("captain"));
    }

    #[test]
    fn restored_tags_map_back_to_panels() {
        let argv = |t: &str| panel_for_tag("/c", t).map(|p| p.argv);
        assert_eq!(
            argv("sidebar"),
            Some(vec!["/c".into(), "panel".into(), "sidebar".into()])
        );
        assert_eq!(
            argv("agent:t_1"),
            Some(vec![
                "/c".into(),
                "panel".into(),
                "agent".into(),
                "t_1".into()
            ])
        );
        assert_eq!(
            argv("page:t_1"),
            Some(vec![
                "/c".into(),
                "panel".into(),
                "task".into(),
                "t_1".into()
            ])
        );
        assert_eq!(argv("mine"), None);
    }

    #[test]
    fn task_window_is_page_then_agent() {
        let LayoutSpec::Split {
            dir,
            size,
            first,
            second,
        } = task_layout("/c", "t_1", Some("t_2"))
        else {
            panic!("not a split");
        };
        assert_eq!(dir, Split::Vertical);
        assert_eq!(size, Some(Size::Percent(PAGE_PERCENT)));
        let (LayoutSpec::Pane(page), LayoutSpec::Pane(agent)) = (*first, *second) else {
            panic!("not two panes");
        };
        assert_eq!(page.argv, ["/c", "panel", "task", "t_1", "--select", "t_2"]);
        assert_eq!(page.tag.as_deref(), Some("page:t_1"));
        assert_eq!(agent.tag.as_deref(), Some("agent:t_1"));
    }

    #[test]
    fn captain_binds_new_task_and_archive_keys() {
        let b = bindings("/c");
        assert_eq!(b[&'c'].pane.argv, ["/c", "panel", "new"]);
        assert_eq!(b[&'h'].pane.argv, ["/c", "panel", "archived"]);
        assert_eq!(b[&'k'].pane.argv, ["/c", "panel", "connectors"]);
        assert_eq!(b[&'B'].pane.argv, ["/c", "panel", "web"]);
        assert_eq!(b[&'w'].pane.argv, ["/c", "panel", "wiki"]);
        assert_eq!(b[&'a'].pane.argv, ["/c", "panel", "next-ask"]);
    }

    #[test]
    fn window_names_are_cut() {
        assert_eq!(window_name("Fix CI"), "Fix CI");
        assert_eq!(
            window_name("一二三四五六七八九十一二三四五六七"),
            "一二三四五六七八九十一二三四五六…"
        );
    }
}
