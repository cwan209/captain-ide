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
            let opts = captain_mux::server::Options {
                state: Some(socket.with_file_name("layout.json")),
            };
            captain_mux::server::run_with(socket, &opts)
                .map_err(|e| internal(&format!("{e:#}")))?;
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
    if list(&socket).is_err() {
        start_server(&exe, &socket)?;
    }
    respawn_restored(&exe, &socket);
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
        _ => tag
            .strip_prefix("agent:")
            .map(|task| panel(exe, &["agent", task], tag)),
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

/// Shows a task's agent terminal in its own window, opening the window the first time.
pub fn open_task_window(socket: &Path, task: &str, title: &str) -> Result<(), String> {
    let tag = format!("task:{task}");
    match request(
        socket,
        &Request::SelectWindow {
            target: WindowTarget::Tag(tag.clone()),
        },
    ) {
        Ok(Ok(_)) => return Ok(()),
        Ok(Err(_)) => {}
        Err(e) => return Err(e.to_string()),
    }
    let exe = current_exe().map_err(|e| e.body.message)?;
    let req = Request::NewWindow {
        name: Some(window_name(title)),
        tag: Some(tag),
        layout: LayoutSpec::Pane(panel(&exe, &["agent", task], &format!("agent:{task}"))),
        select: Some(true),
    };
    match request(socket, &req) {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => Err(e.message),
        Err(e) => Err(e.to_string()),
    }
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
        assert_eq!(argv("mine"), None);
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
