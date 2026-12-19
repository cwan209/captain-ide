//! Drives the real `capi-mux` binary inside a pty, with a second emulator standing in for the
//! user's terminal, and reads the screen the way a person would see it.

// The harness helpers are test code outside #[test] fns; failing loudly is the point.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::large_stack_arrays
)]

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::Processor;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};

#[derive(Clone)]
struct Replies(Sender<String>, Arc<Mutex<Option<String>>>);
impl EventListener for Replies {
    fn send_event(&self, e: Event) {
        match e {
            Event::PtyWrite(s) => {
                let _ = self.0.send(s);
            }
            // What the mux put on the "user's" clipboard with OSC 52.
            Event::ClipboardStore(_, text) => {
                if let Ok(mut c) = self.1.lock() {
                    *c = Some(text);
                }
            }
            _ => {}
        }
    }
}

struct Size(usize, usize);
impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.1
    }
    fn screen_lines(&self) -> usize {
        self.1
    }
    fn columns(&self) -> usize {
        self.0
    }
}

struct Outer {
    term: Arc<Mutex<Term<Replies>>>,
    clipboard: Arc<Mutex<Option<String>>>,
    /// Every byte the client wrote to its terminal, for what the emulator drops (OSC 9).
    raw: Arc<Mutex<Vec<u8>>>,
    writer: Box<dyn Write + Send>,
    replies: Receiver<String>,
    socket: PathBuf,
    _dir: TempDir,
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const COLS: u16 = 100;
const ROWS: u16 = 30;

impl Outer {
    fn start(argv: &[&str]) -> Outer {
        let dir = std::env::temp_dir().join(format!(
            "capi-mux-e2e-{}-{}",
            std::process::id(),
            rand_suffix()
        ));
        std::fs::create_dir_all(&dir).expect("tempdir");
        let socket = dir.join("s");
        Outer::start_on(argv, dir, socket)
    }

    fn start_on(argv: &[&str], dir: PathBuf, socket: PathBuf) -> Outer {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: ROWS,
                cols: COLS,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("openpty");
        let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_capi-mux"));
        cmd.args(["--socket", socket.to_str().expect("utf8")]);
        cmd.arg("attach");
        if !argv.is_empty() {
            cmd.arg("--");
            cmd.args(argv);
        }
        cmd.env("SHELL", "/bin/sh");
        cmd.env("PS1", "$ ");
        cmd.env("ENV", "");
        // As if started from Terminal.app; panes must not see these (see shell_sees_its_own_terminal).
        cmd.env("TERM_PROGRAM", "Apple_Terminal");
        cmd.env("TERM_SESSION_ID", "outer-window-1");
        // A UTF-8 locale for the inner shell: macOS /bin/sh (bash) mangles typed CJK
        // into "--------" when LANG is empty (e.g. under a launchd/agent environment).
        cmd.env("LANG", "en_US.UTF-8");
        cmd.cwd(&dir);
        pair.slave.spawn_command(cmd).expect("spawn");
        let mut reader = pair.master.try_clone_reader().expect("reader");
        let writer = pair.master.take_writer().expect("writer");
        let (rtx, rrx) = mpsc::channel();
        let clipboard = Arc::new(Mutex::new(None));
        let term = Arc::new(Mutex::new(Term::new(
            Config {
                kitty_keyboard: true,
                ..Config::default()
            },
            &Size(usize::from(COLS), usize::from(ROWS)),
            Replies(rtx, Arc::clone(&clipboard)),
        )));
        let t2 = Arc::clone(&term);
        let raw = Arc::new(Mutex::new(Vec::new()));
        let raw2 = Arc::clone(&raw);
        thread::spawn(move || {
            let _keep = pair.master;
            let mut p: Processor = Processor::new();
            let mut buf = [0u8; 65536];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if let Ok(mut r) = raw2.lock() {
                    r.extend_from_slice(&buf[..n]);
                }
                let Ok(mut t) = t2.lock() else { return };
                p.advance(&mut *t, &buf[..n]);
            }
        });
        Outer {
            term,
            clipboard,
            raw,
            writer,
            replies: rrx,
            socket,
            _dir: TempDir(dir),
        }
    }

    fn pump(&mut self) {
        while let Ok(r) = self.replies.try_recv() {
            let _ = self.writer.write_all(r.as_bytes());
        }
    }

    fn send(&mut self, s: &str) {
        self.pump();
        if let Err(e) = self
            .writer
            .write_all(s.as_bytes())
            .and_then(|()| self.writer.flush())
        {
            panic!("client gone ({e}); {}", self.diag());
        }
        thread::sleep(Duration::from_millis(60));
    }

    fn screen(&self) -> Vec<String> {
        let t = self.term.lock().expect("lock");
        let g = t.grid();
        (0..g.screen_lines())
            .map(|y| {
                let row = &g[Line(y as i32)];
                let mut s = String::new();
                for x in 0..g.columns() {
                    let c = &row[Column(x)];
                    if c.flags
                        .contains(alacritty_terminal::term::cell::Flags::WIDE_CHAR_SPACER)
                    {
                        continue;
                    }
                    s.push(c.c);
                }
                s.trim_end().to_string()
            })
            .collect()
    }

    /// Like `wait_for`, but only fails once the screen has stopped changing for 10 s: for output that
    /// is slow to produce (a forking shell loop on a busy macOS runner took over 10 s in all) but must
    /// never stall, which is what the case is about.
    fn wait_while_moving(&mut self, what: &str, f: impl Fn(&[String]) -> bool) -> Vec<String> {
        let hard = Instant::now() + Duration::from_secs(90);
        let mut quiet = Instant::now() + Duration::from_secs(10);
        let mut last = Vec::new();
        loop {
            self.pump();
            let s = self.screen();
            if f(&s) {
                return s;
            }
            if s != last {
                last.clone_from(&s);
                quiet = Instant::now() + Duration::from_secs(10);
            }
            let now = Instant::now();
            assert!(
                now <= quiet && now <= hard,
                "{} waiting for {what}; {}",
                if now > hard {
                    "timed out"
                } else {
                    "output stalled"
                },
                self.diag()
            );
            thread::sleep(Duration::from_millis(30));
        }
    }

    fn wait_for(&mut self, what: &str, f: impl Fn(&[String]) -> bool) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.pump();
            let s = self.screen();
            if f(&s) {
                return s;
            }
            assert!(
                Instant::now() <= deadline,
                "timed out waiting for {what}; {}",
                self.diag()
            );
            thread::sleep(Duration::from_millis(30));
        }
    }

    fn diag(&self) -> String {
        format!(
            "screen:\n{}\nserver log: {:?}",
            self.screen().join("\n"),
            std::fs::read_to_string(self.socket.with_extension("log"))
        )
    }

    fn border_col(screen: &[String], row: usize) -> Option<usize> {
        screen.get(row)?.chars().position(|c| c == '│')
    }
}

impl Drop for Outer {
    fn drop(&mut self) {
        let _ = std::process::Command::new(env!("CARGO_BIN_EXE_capi-mux"))
            .args([
                "--socket",
                self.socket.to_str().unwrap_or_default(),
                "kill-server",
            ])
            .output();
    }
}

/// Unique per test in this process. A clock is not enough: macOS time has microsecond
/// resolution, and parallel tests starting in the same microsecond shared one server.
fn rand_suffix() -> usize {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

#[test]
fn shell_runs_and_shows_cjk() {
    let mut o = Outer::start(&["/bin/sh"]);
    o.wait_for("status bar", |s| s.iter().any(|l| l.contains("capi-mux")));
    o.send("echo 'hi 中文 ok'\r");
    o.wait_for("echo output", |s| s.iter().any(|l| l == "hi 中文 ok"));
}

#[test]
fn split_drag_and_close() {
    let mut o = Outer::start(&["/bin/sh"]);
    o.wait_for("status bar", |s| s.iter().any(|l| l.contains("capi-mux")));
    o.send("\x02%");
    let s = o.wait_for("vertical border", |s| Outer::border_col(s, 0).is_some());
    let col = Outer::border_col(&s, 0).unwrap_or(0);
    assert!((48..=51).contains(&col), "border at {col}");

    // The new pane has focus; type there and see it right of the border.
    o.send("echo right-side\r");
    o.wait_for("text in right pane", |s| {
        s.iter()
            .any(|l| l.find("right-side").is_some_and(|i| i > col))
    });

    // Drag the border with the mouse from its column to column 20.
    o.send(&format!("\x1b[<0;{};5M", col + 1));
    o.send("\x1b[<32;30;5M");
    o.send("\x1b[<32;21;5M");
    o.send("\x1b[<0;21;5m");
    o.wait_for("border moved", |s| Outer::border_col(s, 0) == Some(20));

    // Keyboard resize moves it back to the right.
    o.send("\x02\x1b[1;5C");
    o.wait_for("border nudged", |s| {
        Outer::border_col(s, 0).is_some_and(|c| c > 20)
    });

    // Split the right pane top/bottom, then close it with exit.
    o.send("\x02\"");
    o.wait_for("horizontal border", |s| s.iter().any(|l| l.contains("───")));
    o.send("exit\r");
    o.wait_for("pane gone", |s| !s.iter().any(|l| l.contains("───")));
}

#[test]
fn click_focuses_pane() {
    let mut o = Outer::start(&["/bin/sh"]);
    o.wait_for("status bar", |s| s.iter().any(|l| l.contains("capi-mux")));
    o.send("\x02%");
    o.wait_for("border", |s| Outer::border_col(s, 0).is_some());
    // Click in the left pane and type there.
    o.send("\x1b[<0;5;10M\x1b[<0;5;10m");
    o.send("echo left-side\r");
    o.wait_for("text in left pane", |s| {
        s.iter()
            .any(|l| l.find("left-side").is_some_and(|i| i < 20))
    });
}

#[test]
fn throughput_flood_renders_last_line() {
    let mut o = Outer::start(&["/bin/sh"]);
    o.wait_for("status bar", |s| s.iter().any(|l| l.contains("capi-mux")));
    let start = Instant::now();
    o.send("seq 1 200000; echo DONE-FLOOD\r");
    o.wait_for("flood finished", |s| s.iter().any(|l| l == "DONE-FLOOD"));
    let took = start.elapsed();
    eprintln!("200k lines through the mux in {took:?}");
    assert!(took < Duration::from_secs(10));
}

/// A client that never reads (a frozen terminal) must not stall the server for everyone else.
#[test]
fn a_client_that_stops_reading_does_not_block_others() {
    let mut o = Outer::start(&["/bin/sh"]);
    o.wait_for("status bar", |s| s.iter().any(|l| l.contains("capi-mux")));
    let mut stuck = std::os::unix::net::UnixStream::connect(&o.socket).expect("connect");
    let hello = captain_mux::proto::Hello {
        cols: COLS,
        rows: ROWS,
        ..captain_mux::proto::Hello::default()
    };
    captain_mux::proto::write_frame(
        &mut stuck,
        captain_mux::proto::HELLO,
        &serde_json::to_vec(&hello).expect("json"),
    )
    .expect("hello");
    // Hundreds of whole-screen repaints: far more than any socket buffer holds.
    o.send(
        "i=0; while [ $i -lt 150 ]; do seq -f '%090.0f' $i $((i+40)); i=$((i+1)); sleep 0.01; done; echo DONE-WITH-STUCK\r",
    );
    o.wait_while_moving("repaints finished despite the stuck client", |s| {
        s.iter().any(|l| l == "DONE-WITH-STUCK")
    });
    drop(stuck);
}

#[test]
fn detach_and_reattach_keeps_pane() {
    let mut o = Outer::start(&["/bin/sh"]);
    o.wait_for("status bar", |s| s.iter().any(|l| l.contains("capi-mux")));
    o.send("echo before-detach\r");
    o.wait_for("echo", |s| s.iter().any(|l| l == "before-detach"));
    o.send("\x02d");
    o.wait_for("detached", |s| {
        s.iter().any(|l| l.contains("[capi-mux: detached]"))
    });
    // The server must outlive its last client.
    let alive = std::os::unix::net::UnixStream::connect(&o.socket);
    assert!(
        alive.is_ok(),
        "server gone after detach ({alive:?}); log: {:?}",
        std::fs::read_to_string(o.socket.with_extension("log"))
    );
    drop(alive);
    // A new client on the same socket sees the same pane, still running.
    let dir = std::env::temp_dir().join(format!("capi-mux-e2e-re-{}", rand_suffix()));
    std::fs::create_dir_all(&dir).expect("dir");
    let mut o2 = Outer::start_on(&[], dir, o.socket.clone());
    o2.send("echo after-reattach\r");
    o2.wait_for("same shell", |s| {
        s.iter().any(|l| l == "before-detach") && s.iter().any(|l| l == "after-reattach")
    });
}

#[test]
fn shell_sees_its_own_terminal() {
    let mut o = Outer::start(&["/bin/sh"]);
    o.wait_for("status bar", |s| s.iter().any(|l| l.contains("capi-mux")));
    o.send("echo \"S=[$TERM_SESSION_ID] P=[$TERM_PROGRAM]\"\r");
    o.wait_for("env", |s| s.iter().any(|l| l == "S=[] P=[capi-mux]"));
}

#[test]
fn notifications_reach_the_real_terminal() {
    let mut o = Outer::start(&["/bin/sh"]);
    o.wait_for("status bar", |s| s.iter().any(|l| l.contains("capi-mux")));
    o.send("printf '\\033]9;NOTE-FROM-PANE\\033\\\\'; echo; printf '\\007'; echo SENT\r");
    o.wait_for("printed", |s| s.iter().any(|l| l == "SENT"));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let raw = o.raw.lock().expect("raw").clone();
        let has = |needle: &[u8]| raw.windows(needle.len()).any(|w| w == needle);
        // Re-sent with BEL as terminator; then the bare BEL in its own frame.
        if has(b"\x1b]9;NOTE-FROM-PANE\x07") && raw.split(|&b| b == 0x07).count() > 2 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "not passed through; {}",
            o.diag()
        );
        thread::sleep(Duration::from_millis(50));
    }
}

/// Manual check: `cargo test --test e2e claude_screen -- --ignored --nocapture` prints what Claude
/// Code draws inside a pane next to a shell.
#[test]
#[ignore = "needs the claude CLI; prints the screen for a person to look at"]
fn claude_screen() {
    let mut o = Outer::start(&["/bin/sh"]);
    o.wait_for("status bar", |s| s.iter().any(|l| l.contains("capi-mux")));
    o.send("\x02%");
    o.send("claude\r");
    thread::sleep(Duration::from_secs(8));
    o.pump();
    println!("{}", o.screen().join("\n"));
}

mod control {
    use super::*;
    use captain_mux::control::{
        LayoutSpec, PaneSpec, Reply, Request, Size, Target, WindowTarget, request,
    };
    use captain_mux::layout::Split;

    fn ok(o: &Outer, r: &Request) -> Reply {
        match request(&o.socket, r) {
            Ok(Ok(reply)) => reply,
            other => panic!("{r:?} failed: {other:?}"),
        }
    }

    fn sh(tag: &str, script: &str) -> PaneSpec {
        PaneSpec {
            argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
            tag: Some(tag.into()),
            ..PaneSpec::default()
        }
    }

    /// A window opened from Home (the new-task form) returns Home when it ends, not to the
    /// window listed before it (Mac mini 12/19: Esc in the form showed the last task page).
    #[test]
    fn a_closed_window_goes_back_to_the_one_that_opened_it() {
        let mut o = Outer::start(&["/bin/sh"]);
        o.wait_for("status bar", |s| s.iter().any(|l| l.contains("capi-mux")));
        let open = |name: &str, script: &str| Request::NewWindow {
            name: Some(name.into()),
            tag: None,
            layout: LayoutSpec::Pane(sh(name, script)),
            select: Some(true),
        };
        ok(&o, &open("task", "exec sleep 600"));
        ok(
            &o,
            &Request::SelectWindow {
                target: WindowTarget::Index(0),
            },
        );
        ok(&o, &open("form", "sleep 1"));
        let end = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let Reply::List { windows } = ok(&o, &Request::List) else {
                panic!("not a list");
            };
            if windows.len() == 2 {
                assert!(windows[0].active, "{windows:?}");
                break;
            }
            assert!(
                std::time::Instant::now() < end,
                "form never closed: {windows:?}"
            );
            thread::sleep(Duration::from_millis(100));
        }
    }

    #[test]
    fn sidebar_split_by_tag_keeps_its_width() {
        let mut o = Outer::start(&["/bin/sh"]);
        o.wait_for("status bar", |s| s.iter().any(|l| l.contains("capi-mux")));
        let Reply::List { windows } = ok(&o, &Request::List) else {
            panic!("not a list");
        };
        let first = windows[0].panes[0].id;
        let reply = ok(
            &o,
            &Request::Split {
                target: Target::Id(first),
                dir: Split::Horizontal,
                size: Some(Size::Cells(20)),
                before: true,
                pane: sh("sidebar", "echo SIDEBAR; exec sleep 600"),
                focus: Some(false),
            },
        );
        assert!(matches!(reply, Reply::Pane { .. }));
        o.wait_for("sidebar at col 0..20", |s| {
            Outer::border_col(s, 0) == Some(20) && s.iter().any(|l| l.starts_with("SIDEBAR"))
        });
        // Focus stayed on the shell: typing lands right of the sidebar.
        o.send("echo typed-here\r");
        o.wait_for("typed in shell", |s| {
            s.iter()
                .any(|l| l.find("typed-here").is_some_and(|i| i > 20))
        });
        // Respawn the sidebar by tag: same place, new program.
        ok(
            &o,
            &Request::Respawn {
                target: Target::Tag("sidebar".into()),
                pane: sh("sidebar", "echo REBORN; exec sleep 600"),
            },
        );
        o.wait_for("respawned", |s| {
            s.iter().any(|l| l.starts_with("REBORN")) && Outer::border_col(s, 0) == Some(20)
        });
        let Reply::List { windows } = ok(&o, &Request::List) else {
            panic!("not a list");
        };
        let side = &windows[0].panes[0];
        assert_eq!(side.tag.as_deref(), Some("sidebar"));
        assert_eq!(side.cols, 20);
        assert!(windows[0].panes[1].focused);
        // Kill by tag: the shell takes the whole width again.
        ok(
            &o,
            &Request::Kill {
                target: Target::Tag("sidebar".into()),
            },
        );
        o.wait_for("sidebar gone", |s| Outer::border_col(s, 0).is_none());
        let err = request(
            &o.socket,
            &Request::Focus {
                target: Target::Tag("sidebar".into()),
            },
        );
        assert!(matches!(err, Ok(Err(_))), "{err:?}");
    }

    /// A server that dies (kill-server stands in for logout or a reboot) comes back with the
    /// same windows, split sizes and tags, each shell in its old directory, marked for its owner
    /// to respawn.
    #[test]
    fn layout_survives_a_server_restart() {
        let mut o = Outer::start(&["/bin/sh"]);
        o.wait_for("status bar", |s| s.iter().any(|l| l.contains("capi-mux")));
        let Reply::List { windows } = ok(&o, &Request::List) else {
            panic!("not a list");
        };
        let first = windows[0].panes[0].id;
        ok(
            &o,
            &Request::Split {
                target: Target::Id(first),
                dir: Split::Horizontal,
                size: Some(Size::Cells(20)),
                before: true,
                pane: sh("sidebar", "echo SIDEBAR; exec sleep 600"),
                focus: Some(false),
            },
        );
        // Saved before the reply, not on the next 2 s tick.
        assert!(saved(&o).contains("sidebar"), "{}", saved(&o));
        ok(
            &o,
            &Request::NewWindow {
                name: Some("上线个人博客".into()),
                tag: Some("task:1".into()),
                layout: LayoutSpec::Pane(sh("agent:1", "exec sleep 600")),
                select: Some(false),
            },
        );
        o.send("mkdir -p kept-dir && cd kept-dir && echo IN-$(basename $PWD)\r");
        o.wait_for("cd", |s| s.iter().any(|l| l.contains("IN-kept-dir")));
        let state = o.socket.with_extension("layout.json");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let text = std::fs::read_to_string(&state).unwrap_or_default();
            if text.contains("sidebar") && text.contains("kept-dir") {
                break;
            }
            assert!(Instant::now() < deadline, "layout not saved: {text:?}");
            thread::sleep(Duration::from_millis(100));
        }
        let killed = std::process::Command::new(env!("CARGO_BIN_EXE_capi-mux"))
            .args(["--socket", o.socket.to_str().expect("utf8"), "kill-server"])
            .output()
            .expect("kill-server");
        assert!(killed.status.success());
        o.wait_for("client sees the server go", |s| {
            s.iter().any(|l| l.contains("[capi-mux:"))
        });

        let dir = std::env::temp_dir().join(format!("capi-mux-e2e-restore-{}", rand_suffix()));
        std::fs::create_dir_all(&dir).expect("dir");
        let mut o2 = Outer::start_on(&[], dir, o.socket.clone());
        o2.wait_for("restored split", |s| Outer::border_col(s, 0) == Some(20));
        let Reply::List { windows } = ok(&o2, &Request::List) else {
            panic!("not a list");
        };
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[1].name, "上线个人博客");
        assert_eq!(windows[1].tag.as_deref(), Some("task:1"));
        let panes = &windows[0].panes;
        assert_eq!(panes.len(), 2);
        assert_eq!(panes[0].tag.as_deref(), Some("sidebar"));
        assert_eq!(panes[0].cols, 20);
        assert!(panes.iter().all(|p| p.restored));
        assert!(panes[1].focused);
        o2.send("echo AT-$(basename $PWD)\r");
        o2.wait_for("shell in its old directory", |s| {
            s.iter().any(|l| l.contains("AT-kept-dir"))
        });
        ok(
            &o2,
            &Request::Respawn {
                target: Target::Tag("sidebar".into()),
                pane: sh("sidebar", "echo SIDEBAR-AGAIN; exec sleep 600"),
            },
        );
        let Reply::List { windows } = ok(&o2, &Request::List) else {
            panic!("not a list");
        };
        assert!(!windows[0].panes[0].restored);
        assert!(windows[0].panes[1].restored);
    }

    /// An agent in a window nobody is looking at must still draw at the real width.
    #[test]
    fn background_window_has_the_client_size() {
        let mut o = Outer::start(&["/bin/sh"]);
        o.wait_for("status bar", |s| s.iter().any(|l| l.contains("capi-mux")));
        ok(
            &o,
            &Request::NewWindow {
                name: None,
                tag: Some("bg".into()),
                layout: LayoutSpec::Pane(sh("bg-pane", "exec sleep 600")),
                select: Some(false),
            },
        );
        // A smaller second client shrinks the session; the hidden window must follow.
        let mut small = std::os::unix::net::UnixStream::connect(&o.socket).expect("connect");
        let hello = captain_mux::proto::Hello {
            cols: 60,
            rows: 20,
            ..captain_mux::proto::Hello::default()
        };
        captain_mux::proto::write_frame(
            &mut small,
            captain_mux::proto::HELLO,
            &serde_json::to_vec(&hello).expect("json"),
        )
        .expect("hello");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let Reply::List { windows } = ok(&o, &Request::List) else {
                panic!("not a list");
            };
            let fg = &windows[0].panes[0];
            let bg = &windows[1].panes[0];
            assert!(!windows[1].active);
            if fg.cols == 60 && (bg.cols, bg.rows) == (fg.cols, fg.rows) {
                break;
            }
            assert!(Instant::now() < deadline, "fg {fg:?} bg {bg:?}");
            thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn prefix_split_on_a_no_split_sidebar_splits_the_main_pane() {
        let mut o = Outer::start(&["/bin/sh"]);
        o.wait_for("status bar", |s| s.iter().any(|l| l.contains("capi-mux")));
        let Reply::List { windows } = ok(&o, &Request::List) else {
            panic!("not a list");
        };
        let first = windows[0].panes[0].id;
        ok(
            &o,
            &Request::Split {
                target: Target::Id(first),
                dir: Split::Horizontal,
                size: Some(Size::Cells(20)),
                before: true,
                pane: PaneSpec {
                    no_split: Some(true),
                    ..sh("sidebar", "exec sleep 600")
                },
                focus: Some(true),
            },
        );
        o.send("\x02%");
        // The key travels through the client process; the list request does not, so wait.
        let deadline = Instant::now() + Duration::from_secs(5);
        let windows = loop {
            let Reply::List { windows } = ok(&o, &Request::List) else {
                panic!("not a list");
            };
            if windows[0].panes.len() == 3 {
                break windows;
            }
            assert!(Instant::now() < deadline, "no split: {windows:?}");
            thread::sleep(Duration::from_millis(50));
        };
        let panes = &windows[0].panes;
        assert_eq!(panes[0].tag.as_deref(), Some("sidebar"));
        assert_eq!(panes[0].cols, 20);
        assert!(panes[2].focused, "new pane takes focus: {panes:?}");
    }

    fn saved(o: &Outer) -> String {
        std::fs::read_to_string(o.socket.with_extension("layout.json")).unwrap_or_default()
    }

    fn wait_saved(o: &Outer, what: &str, f: impl Fn(&str) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !f(&saved(o)) {
            assert!(Instant::now() < deadline, "{what}: {:?}", saved(o));
            thread::sleep(Duration::from_millis(100));
        }
    }

    /// At logout every program dies by a signal before the server does; saving then would
    /// replace the layout with an empty one. A pane killed by a signal is kept in the saved
    /// layout until someone types again.
    #[test]
    fn signal_deaths_do_not_overwrite_the_saved_layout() {
        let mut o = Outer::start(&["/bin/sh"]);
        o.wait_for("status bar", |s| s.iter().any(|l| l.contains("capi-mux")));
        let Reply::List { windows } = ok(&o, &Request::List) else {
            panic!("not a list");
        };
        let first = windows[0].panes[0].id;
        let Reply::Pane { id } = ok(
            &o,
            &Request::Split {
                target: Target::Id(first),
                dir: Split::Horizontal,
                size: None,
                before: false,
                pane: sh("victim", "echo VICTIM; exec sleep 600"),
                focus: Some(false),
            },
        ) else {
            panic!("not a pane");
        };
        wait_saved(&o, "victim saved", |t| t.contains("victim"));
        let Reply::List { windows } = ok(&o, &Request::List) else {
            panic!("not a list");
        };
        let pid = windows[0]
            .panes
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.pid)
            .expect("victim pid");
        let k = std::process::Command::new("kill")
            .args(["-9", &pid.to_string()])
            .status()
            .expect("kill");
        assert!(k.success());
        o.wait_for("victim pane closed", |s| Outer::border_col(s, 0).is_none());
        thread::sleep(Duration::from_millis(2500));
        assert!(saved(&o).contains("victim"), "{}", saved(&o));
        o.send("echo awake\r");
        wait_saved(&o, "layout saved again after input", |t| {
            !t.contains("victim")
        });
    }

    #[test]
    fn windows_switch_by_key_and_request() {
        let mut o = Outer::start(&["/bin/sh"]);
        o.wait_for("status bar", |s| s.iter().any(|l| l.contains("capi-mux")));
        ok(
            &o,
            &Request::NewWindow {
                name: Some("tasks".into()),
                tag: Some("w-tasks".into()),
                layout: LayoutSpec::Split {
                    dir: Split::Vertical,
                    size: Some(Size::Percent(30)),
                    first: Box::new(LayoutSpec::Pane(sh("top", "echo TOP-PANE; exec sleep 600"))),
                    second: Box::new(LayoutSpec::Pane(sh(
                        "bottom",
                        "echo BOTTOM-PANE; exec sleep 600",
                    ))),
                },
                select: Some(true),
            },
        );
        let s = o.wait_for("second window", |s| {
            s.iter().any(|l| l.starts_with("TOP-PANE"))
                && s.iter().any(|l| l.starts_with("BOTTOM-PANE"))
        });
        let border = s.iter().position(|l| l.starts_with("───")).unwrap_or(0);
        assert!((7..=10).contains(&border), "border row {border}");
        assert!(s.iter().any(|l| l.contains("1:tasks")));
        o.send("\x020");
        o.wait_for("back to window 0", |s| {
            !s.iter().any(|l| l.starts_with("TOP-PANE"))
        });
        ok(
            &o,
            &Request::SelectWindow {
                target: WindowTarget::Tag("w-tasks".into()),
            },
        );
        o.wait_for("window by tag", |s| {
            s.iter().any(|l| l.starts_with("TOP-PANE"))
        });
        // Duplicate tags are refused.
        let dup = request(
            &o.socket,
            &Request::Split {
                target: Target::Tag("top".into()),
                dir: Split::Horizontal,
                size: None,
                before: false,
                pane: sh("bottom", "true"),
                focus: None,
            },
        );
        assert!(matches!(dup, Ok(Err(_))), "{dup:?}");
        // Closing both panes closes the window; the first window is shown again.
        ok(
            &o,
            &Request::Kill {
                target: Target::Tag("top".into()),
            },
        );
        ok(
            &o,
            &Request::Kill {
                target: Target::Tag("bottom".into()),
            },
        );
        o.wait_for("window closed", |s| {
            !s.iter().any(|l| l.contains("1:tasks"))
        });
    }
}

#[test]
fn split_starts_in_the_focused_shells_directory() {
    let mut o = Outer::start(&["/bin/sh"]);
    o.wait_for("status bar", |s| s.iter().any(|l| l.contains("capi-mux")));
    let sub = o.socket.with_file_name("sub-dir");
    std::fs::create_dir_all(&sub).expect("mkdir");
    let sub = sub.canonicalize().expect("canonical");
    o.send(&format!("cd {}\r", sub.display()));
    o.send("\x02%");
    o.wait_for("border", |s| Outer::border_col(s, 0).is_some());
    o.send("pwd\r");
    let want = sub.display().to_string();
    // The right pane is narrow; the path may wrap, so compare with whitespace removed.
    o.wait_for("pwd in new pane", |s| {
        let col = Outer::border_col(s, 0).unwrap_or(0);
        let right: String = s
            .iter()
            .map(|l| l.chars().skip(col + 1).collect::<String>())
            .collect();
        right.contains(&want)
    });
}

#[test]
fn mouse_drag_selects_and_copies() {
    let mut o = Outer::start(&["/bin/sh"]);
    o.wait_for("status bar", |s| s.iter().any(|l| l.contains("capi-mux")));
    o.send("clear; echo 'alpha copy-me-please omega'\r");
    let s = o.wait_for("text", |s| {
        s.iter().any(|l| l.starts_with("alpha copy-me-please"))
    });
    let row = s
        .iter()
        .position(|l| l.starts_with("alpha copy-me-please"))
        .unwrap_or(0)
        + 1;
    // Drag from column 7 to 20 (1-based), over "copy-me-please".
    o.send(&format!("\x1b[<0;7;{row}M"));
    o.send(&format!("\x1b[<32;14;{row}M"));
    o.send(&format!("\x1b[<32;20;{row}M"));
    o.send(&format!("\x1b[<0;20;{row}m"));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        o.pump();
        let got = o.clipboard.lock().ok().and_then(|c| c.clone());
        if got.as_deref() == Some("copy-me-please") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "clipboard: {got:?}; {}",
            o.diag()
        );
        thread::sleep(Duration::from_millis(30));
    }
}

#[test]
fn keyboard_copy_mode_copies_a_word() {
    let mut o = Outer::start(&["/bin/sh"]);
    o.wait_for("status bar", |s| s.iter().any(|l| l.contains("capi-mux")));
    o.send("echo word-to-copy; echo after\r");
    o.wait_for("output", |s| s.iter().any(|l| l == "after"));
    o.send("\x02[");
    o.wait_for("copy mode on", |s| s.iter().any(|l| l.contains(" COPY ")));
    // Up past "after" to "word-to-copy", select it, copy.
    o.send("kk0vEy");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        o.pump();
        let got = o.clipboard.lock().ok().and_then(|c| c.clone());
        if got.as_deref() == Some("word-to-copy") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "clipboard: {got:?}; {}",
            o.diag()
        );
        thread::sleep(Duration::from_millis(30));
    }
    o.wait_for("copy mode off", |s| !s.iter().any(|l| l.contains(" COPY ")));
    // Keys reach the shell again.
    o.send("echo back-to-shell\r");
    o.wait_for("typing works", |s| s.iter().any(|l| l == "back-to-shell"));
}

#[test]
fn panes_that_ask_hear_focus_in_and_out() {
    // A program that turned on focus reporting (DECSET 1004) and names what it hears.
    let script = r"import os,tty
tty.setraw(0)
os.write(1,b'\x1b[?1004hready\r\n')
while True:
    b=os.read(0,64)
    if b'\x1b[I' in b: os.write(1,b'FOCUS-IN\r\n')
    if b'\x1b[O' in b: os.write(1,b'FOCUS-OUT\r\n')
";
    let mut o = Outer::start(&["python3", "-c", script]);
    o.wait_for("program ready", |s| s.iter().any(|l| l.contains("ready")));
    // It has focus when it asks: told at once.
    o.wait_for("told it has focus", |s| {
        s.iter().any(|l| l.contains("FOCUS-IN"))
    });
    // Split: the new pane takes focus, the program loses it.
    o.send("\x02%");
    o.wait_for("focus out", |s| s.iter().any(|l| l.contains("FOCUS-OUT")));
    o.send("\x02o");
    o.wait_for("focus in again", |s| {
        s.iter().filter(|l| l.contains("FOCUS-IN")).count() == 2
    });
}
