// Test helpers outside #[test] fns are not covered by clippy.toml's allow-*-in-tests.
#![allow(clippy::unwrap_used, clippy::expect_used)]

//! The supervisor with real headless processes: stream lines, log, attach, stdin delivery, the
//! one-process-per-session lock, graceful and forced stops of a whole process group.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use captain_adapters::{LaunchKind, LaunchPlan, SendAction};
use captain_daemon::clock::Clock;
use captain_daemon::supervisor::{
    DeliverResult, ExitInfo, StartResult, StopOptions, Supervisor, SupervisorHooks,
    SupervisorOptions,
};
use captain_daemon::terminal::{TerminalHost, TerminalSink};
use serde_json::{Value, json};

#[derive(Default)]
struct Hooks {
    lines: Mutex<Vec<(String, Value)>>,
    exits: Mutex<Vec<(String, ExitInfo)>>,
}

impl SupervisorHooks for Hooks {
    fn stream_line(&self, run_id: &str, line: Value) {
        self.lines.lock().unwrap().push((run_id.to_owned(), line));
    }
    fn screen_changed(&self, _: &str) {}
    fn exited(&self, run_id: &str, info: ExitInfo) {
        self.exits.lock().unwrap().push((run_id.to_owned(), info));
    }
}

/// Output so far, and how it ended.
type Seen = (Vec<u8>, Option<(Option<i32>, bool)>);

#[derive(Default, Clone)]
struct Sink(Arc<Mutex<Seen>>);

impl TerminalSink for Sink {
    fn output(&self, bytes: &[u8]) {
        self.0.lock().unwrap().0.extend_from_slice(bytes);
    }
    fn ended(&self, exit_code: Option<i32>, stopped_by_us: bool) {
        self.0.lock().unwrap().1 = Some((exit_code, stopped_by_us));
    }
}

fn plan(script: &str, session: &str) -> LaunchPlan {
    let mut env = BTreeMap::new();
    env.insert("PATH".to_owned(), "/usr/bin:/bin".to_owned());
    env.insert("MARK".to_owned(), "from-plan".to_owned());
    LaunchPlan {
        kind: LaunchKind::Headless,
        file: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        env,
        cwd: "/".into(),
        session_ref: session.into(),
        inbox_path: None,
        idle_at_start: false,
        stdin_lines: Some(vec![json!({"type": "user", "text": "first"})]),
        setup_files: vec![],
        preconditions: vec![],
    }
}

fn supervisor(dir: &std::path::Path) -> (Arc<Supervisor>, Arc<Hooks>) {
    let hooks = Arc::new(Hooks::default());
    let mut opts = SupervisorOptions::new(dir.to_path_buf(), hooks.clone(), Clock::system());
    opts.grace = Duration::from_millis(300);
    (Supervisor::new(opts), hooks)
}

async fn until(mut f: impl FnMut() -> bool) {
    for _ in 0..3000 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(f(), "condition not met within 30 s");
}

#[tokio::test]
async fn headless_run_streams_logs_and_takes_stdin() {
    let dir = tempfile::tempdir().unwrap();
    let (sup, hooks) = supervisor(dir.path());
    // Echo each stdin line back as a JSON event; the env is exactly the plan's.
    let script = r#"echo "{\"mark\":\"$MARK\",\"home\":\"${HOME:-none}\"}"; echo oops >&2; while read -r l; do echo "{\"got\":$l}"; done; echo "{\"last\":\"words\"}""#;
    let started = sup.start("r_1", &plan(script, "s1")).await.unwrap();
    let StartResult::Started { pid, pid_start } = started else {
        panic!("not started")
    };
    assert!(pid > 1);
    assert_ne!(pid_start, "unknown");
    // One process per session.
    assert!(sup.start("r_2", &plan("true", "s1")).await.is_err());

    until(|| hooks.lines.lock().unwrap().len() >= 2).await;
    let sink = Sink::default();
    let attached = sup.attach("r_1", 80, 24, Box::new(sink.clone())).unwrap();
    let delivered = sup
        .deliver(
            "r_1",
            &SendAction::Stdin {
                line: json!({"type": "user", "text": "second"}),
            },
            &|_| false,
        )
        .await;
    assert_eq!(delivered, DeliverResult::Delivered);
    until(|| hooks.lines.lock().unwrap().len() >= 3).await;
    let lines = hooks.lines.lock().unwrap().clone();
    assert_eq!(lines[0].1, json!({"mark": "from-plan", "home": "none"}));
    assert_eq!(lines[1].1["got"]["text"], "first");
    assert_eq!(lines[2].1["got"]["text"], "second");
    until(|| String::from_utf8_lossy(&sink.0.lock().unwrap().0).contains("second")).await;
    let text = sup.text("r_1", 50).unwrap().0;
    assert!(
        text.contains("oops") && text.contains("from-plan"),
        "{text}"
    );

    // Stop: stdin EOF ends the loop, so it exits on its own (not signalled).
    let info = sup.stop("r_1", StopOptions::default()).await.unwrap();
    assert_eq!(info.exit_code, Some(0));
    assert!(info.stopped_by_us);
    assert!(!sup.has("r_1"));
    assert_eq!(sink.0.lock().unwrap().1, Some((Some(0), true)));
    // What it prints on its way out is kept but not shown to whoever watches it stop.
    until(|| hooks.lines.lock().unwrap().len() >= 4).await;
    assert!(!String::from_utf8_lossy(&sink.0.lock().unwrap().0).contains("words"));
    assert_eq!(hooks.exits.lock().unwrap().len(), 1);
    drop(attached);
    let log = std::fs::read_to_string(dir.path().join("r_1/output.log")).unwrap();
    assert!(log.contains("from-plan") && log.contains("\r\n"), "{log}");
    // Kept until what the run left running has ended.
    until(|| !dir.path().join("r_1/proc.json").exists()).await;
    // The final keyframe stands for the whole log.
    let kfs =
        captain_daemon::supervisor::keyframes::list_keyframes(&dir.path().join("r_1/output.kf"))
            .unwrap();
    assert_eq!(kfs.last().unwrap().offset, log.len() as u64);
    // The session is free again.
    let again = sup.start("r_3", &plan("true", "s1")).await.unwrap();
    assert!(matches!(again, StartResult::Started { .. }));
}

#[tokio::test]
async fn force_stop_kills_the_whole_group_and_exit_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let (sup, hooks) = supervisor(dir.path());
    // Ignores stdin EOF and SIGTERM-proof child: only the group kill gets them all.
    let script =
        "trap '' TERM; sleep 30 & echo \"{\\\"child\\\":$!}\"; while true; do sleep 1; done";
    sup.start("r_1", &plan(script, "s1")).await.unwrap();
    until(|| !hooks.lines.lock().unwrap().is_empty()).await;
    let child = i32::try_from(hooks.lines.lock().unwrap()[0].1["child"].as_i64().unwrap()).unwrap();
    let info = sup
        .stop(
            "r_1",
            StopOptions {
                force: true,
                ..StopOptions::default()
            },
        )
        .await
        .unwrap();
    assert!(info.stopped_by_us);
    assert_eq!(info.signal, Some(9), "TERM was trapped, so KILL");
    // The background child went with the group.
    until(|| nix::sys::signal::kill(nix::unistd::Pid::from_raw(child), None).is_err()).await;

    // A run that ends on its own is not "stopped by us".
    sup.start("r_2", &plan("exit 3", "s2")).await.unwrap();
    until(|| {
        hooks
            .exits
            .lock()
            .unwrap()
            .iter()
            .any(|(id, _)| id == "r_2")
    })
    .await;
    let exits = hooks.exits.lock().unwrap().clone();
    let (_, e) = exits.iter().find(|(id, _)| id == "r_2").unwrap();
    assert_eq!((e.exit_code, e.stopped_by_us), (Some(3), false));
}

#[tokio::test]
async fn client_sizes_are_clamped_before_the_screen_allocates() {
    let dir = tempfile::tempdir().unwrap();
    let (sup, _hooks) = supervisor(dir.path());
    let mut p = plan("cat >/dev/null", "s1");
    p.kind = LaunchKind::Pty;
    p.stdin_lines = None;
    sup.start("r_1", &p).await.unwrap();
    // A binary resize frame carries any u16: 65535 x 65535 cells would take ~100 GB.
    let attached = sup
        .attach("r_1", 80, 24, Box::new(Sink::default()))
        .unwrap();
    attached.client.resize(u16::MAX, u16::MAX);
    let (_, cols, rows) = sup.text("r_1", 1).unwrap();
    assert_eq!((cols, rows), (1000, 1000));
    attached.client.resize(0, 0);
    let (_, cols, rows) = sup.text("r_1", 1).unwrap();
    assert_eq!(
        (cols, rows),
        (2, 1),
        "zero is raised to the screen's minimum"
    );
    sup.resize("r_1", u16::MAX, 30);
    let (_, cols, rows) = sup.text("r_1", 1).unwrap();
    assert_eq!((cols, rows), (1000, 30));
    drop(attached);
    sup.stop(
        "r_1",
        StopOptions {
            force: true,
            ..StopOptions::default()
        },
    )
    .await
    .unwrap();
}

/// A stopped terminal run keeps its last words in the log, behind a mark, and no keyframe shows
/// them: the replay ends at the screen the person last saw.
#[tokio::test]
async fn a_stopped_pty_run_marks_where_its_exit_begins() {
    let dir = tempfile::tempdir().unwrap();
    let (sup, _) = supervisor(dir.path());
    let mut p = plan(
        "printf 'working'; read -r l; echo Background work is running; sleep 0.1",
        "s1",
    );
    p.kind = LaunchKind::Pty;
    p.file = "/bin/bash".into();
    p.stdin_lines = None;
    sup.start("r_1", &p).await.unwrap();
    until(|| {
        sup.probe("r_1")
            .is_some_and(|s| s.lines.iter().any(|l| l.contains("working")))
    })
    .await;
    let exit = SendAction::Pty {
        bytes: "/exit\r".into(),
        require_input_prompt: false,
    };
    sup.stop(
        "r_1",
        StopOptions {
            exit_actions: vec![exit],
            at_prompt: Some(&|_| true),
            ..StopOptions::default()
        },
    )
    .await
    .unwrap();
    let log = std::fs::read_to_string(dir.path().join("r_1/output.log")).unwrap();
    let mark = log.find("\x1b]7502;captain-stop\x07").expect(&log);
    assert!(log[..mark].contains("working") && !log[..mark].contains("/exit"));
    assert!(log[mark..].contains("Background work"), "{log:?}");
    let kfs =
        captain_daemon::supervisor::keyframes::list_keyframes(&dir.path().join("r_1/output.kf"))
            .unwrap();
    assert!(kfs.iter().any(|k| k.offset == mark as u64));
}

/// A full-screen program shows what fits and nothing scrolls back: the replay of a run stopped
/// under a small terminal had the last few rows only (Mac mini 12/23).
#[tokio::test]
async fn a_stopped_full_screen_run_keeps_its_whole_conversation() {
    full_screen_run_stopped("0").await;
}

/// On a busy machine it answers the new size late, and kept its last screen only (Mac mini 12/24).
#[tokio::test]
async fn a_full_screen_run_that_draws_late_keeps_its_whole_conversation_too() {
    full_screen_run_stopped("0.8").await;
}

/// `late`: how many seconds the program takes before it draws for a new size.
async fn full_screen_run_stopped(late: &str) {
    let dir = tempfile::tempdir().unwrap();
    let (sup, _) = supervisor(dir.path());
    // The terminal ends each `read` after 0.1 s, for the trap to run: macOS's bash 3.2 refuses
    // `read -t 0.05`, and the loop then filled the terminal with errors and never ended.
    // A resize while `draw` prints is drawn after it: drawn from the trap, the rest of the first one
    // landed on top and the screen stayed wrong (12/23).
    // It gives up by itself: nothing stops it once an assert has failed, and the test would hang.
    let script = r"
draw() {
  set -- $(stty size); rows=$1; n=$((rows - 4)); [ $n -gt 60 ] && n=60
  printf '\033[2J\033[H'
  for ((i = 61 - n; i <= 60; i++)); do printf 'line %d\r\n' $i; done
  rule='────────────────────────────────────────'
  printf '\033[%d;1H%s\r\n> \r\n%s' $((rows - 2)) $rule $rule
}
again=0; trap again=1 WINCH
printf '\033[?1049h'; draw
stty -icanon min 0 time 1
for ((t = 0; t < 100; t++)); do
  read -r l && break
  if [ $again = 1 ]; then again=0; sleep $LATE; draw; fi
done
printf '\033[?1049lResume this session with'
";
    let script = format!("LATE={late}\n{script}");
    let mut p = plan(&script, "s1");
    p.kind = LaunchKind::Pty;
    p.file = "/bin/bash".into();
    p.stdin_lines = None;
    sup.start("r_1", &p).await.unwrap();
    let sink = Sink::default();
    let _client = sup.attach("r_1", 40, 12, Box::new(sink.clone())).unwrap();
    until(|| {
        sup.probe("r_1").is_some_and(|s| {
            s.rows == 12 && s.lines[0] == "line 53" && s.lines.iter().any(|l| l.starts_with('>'))
        })
    })
    .await;
    let exit = SendAction::Pty {
        bytes: "/exit\r".into(),
        require_input_prompt: false,
    };
    let opts = StopOptions {
        exit_actions: vec![exit],
        at_prompt: Some(&|_| true),
        ..StopOptions::default()
    };
    sup.stop("r_1", opts).await.unwrap();
    let log = std::fs::read_to_string(dir.path().join("r_1/output.log")).unwrap();
    let mark = log.find("\x1b]7502;captain-stop\x07").expect(&log);
    assert!(!log[..mark].contains("/exit"), "{log:?}");
    let kf = captain_daemon::supervisor::keyframes::read_keyframe(
        &dir.path().join("r_1/output.kf"),
        mark as u64,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        (kf.offset, kf.cols, kf.rows),
        (mark as u64, 40, 12),
        "at the stop, at the size it had"
    );
    assert!(kf.data.contains("line 1\u{1b}[0m\r\n"), "{}", kf.data);
    assert!(kf.data.contains("line 60"), "{}", kf.data);
    assert!(!kf.data.contains("1049h") && !kf.data.contains('>'));
    // Nobody watching saw it drawn again.
    let seen = String::from_utf8_lossy(&sink.0.lock().unwrap().0).into_owned();
    assert!(!seen.contains("line 1\r"), "{seen:?}");
}

#[tokio::test]
async fn pty_run_types_at_its_prompt_and_answers_terminal_queries() {
    let dir = tempfile::tempdir().unwrap();
    let (sup, hooks) = supervisor(dir.path());
    // Asks for the cursor position first (as Claude does at start-up): without the emulator's
    // reply written back, `read` would wait for good.
    let script = r#"printf '\033[6n'; IFS= read -r -d R pos; printf 'ready> '; read -r line; echo "got:$line"; sleep 0.2"#;
    let mut p = plan(script, "s1");
    p.kind = LaunchKind::Pty;
    p.file = "/bin/bash".into();
    p.stdin_lines = None;
    let StartResult::Started { pid, .. } = sup.start("r_1", &p).await.unwrap() else {
        panic!("not started")
    };
    assert!(pid > 1);
    // The tty echoes the emulator's cursor report (`^[[1;1R`) before the prompt.
    until(|| {
        sup.probe("r_1")
            .is_some_and(|s| s.lines.iter().any(|l| l.ends_with("ready>")))
    })
    .await;
    let at_prompt =
        |s: &captain_adapters::ScreenProbe| s.lines.iter().any(|l| l.ends_with("ready>"));
    let sent = sup
        .deliver(
            "r_1",
            &SendAction::Pty {
                bytes: "hello\r".into(),
                require_input_prompt: true,
            },
            &at_prompt,
        )
        .await;
    assert_eq!(sent, DeliverResult::Delivered);
    until(|| {
        sup.text("r_1", 10)
            .is_some_and(|(t, _, _)| t.contains("got:hello"))
    })
    .await;
    until(|| {
        hooks
            .exits
            .lock()
            .unwrap()
            .iter()
            .any(|(id, _)| id == "r_1")
    })
    .await;
    let exits = hooks.exits.lock().unwrap().clone();
    assert_eq!(exits[0].1.exit_code, Some(0));
    let log = std::fs::read_to_string(dir.path().join("r_1/output.log")).unwrap();
    assert!(log.contains("got:hello"), "{log}");
}

/// Exploratory test D15 (12/22): the start queue let an agent out while the daemon was stopping; it
/// was in no list of what to end, and the daemon waited for it for good.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_outlives_a_stop_that_overlaps_its_start() {
    let dir = tempfile::tempdir().unwrap();
    let (sup, _) = supervisor(dir.path());
    let pids = dir.path().join("pids");
    let script = format!("echo $$ >> {}; exec sleep 60", pids.display());
    let starts: Vec<_> = (0..24u64)
        .map(|n| {
            let (sup, plan) = (sup.clone(), plan(&script, &format!("s{n}")));
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(n * 2)).await;
                sup.start(&format!("r{n}"), &plan).await.is_ok()
            })
        })
        .collect();
    tokio::time::sleep(Duration::from_millis(20)).await;
    sup.stop_all().await;
    let mut started = 0;
    for s in starts {
        started += usize::from(s.await.unwrap());
    }
    assert!(started < 24, "the stop came too late to overlap");
    assert!(sup.start("late", &plan(&script, "late")).await.is_err());
    tokio::time::sleep(Duration::from_millis(300)).await;
    for pid in std::fs::read_to_string(&pids).unwrap_or_default().lines() {
        let alive = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", pid])
            .output()
            .unwrap();
        let stat = String::from_utf8_lossy(&alive.stdout).trim().to_owned();
        assert!(stat.is_empty() || stat.starts_with('Z'), "{pid} is {stat}");
    }
}
