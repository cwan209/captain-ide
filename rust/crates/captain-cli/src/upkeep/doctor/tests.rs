use super::*;

struct World {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

fn world() -> World {
    // Not the usual place: on macOS its path alone is longer than a home may be.
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let root = dir.path().to_path_buf();
    World { _dir: dir, root }
}

fn exec_ok(_: &str, args: &[&str], _: Duration) -> ExecResult {
    ExecResult {
        code: 0,
        stdout: if args == ["--version"] {
            "2.1.353 (Claude Code)\n".into()
        } else {
            String::new()
        },
        stderr: String::new(),
    }
}

fn ids(checks: &[Check]) -> Vec<(&str, CheckStatus)> {
    checks.iter().map(|c| (c.id.as_str(), c.status)).collect()
}

#[test]
fn a_dev_binary_with_no_daemon_on_linux() {
    let w = world();
    let bin = w.root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let claude = bin.join("claude");
    std::fs::write(&claude, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let home = w.root.display().to_string();
    let path = bin.display().to_string();
    let env = Env::from_pairs([("HOME", home.as_str()), ("PATH", path.as_str())]);
    let checks = run_checks(&Deps {
        env: &env,
        macos: false,
        exe: w.root.join("target/capi"),
        exec: &exec_ok,
        probe: &|| false,
        status: &|| unreachable!(),
        backups: &|| unreachable!(),
        connectors: &|| unreachable!(),
        repos: &|| unreachable!(),
        pty: &|| Ok(()),
        now_ms: 0,
    });
    assert_eq!(
        ids(&checks),
        [
            ("install", CheckStatus::Warn),
            ("pty", CheckStatus::Ok),
            ("daemon", CheckStatus::Fail),
            ("path", CheckStatus::Warn),
            ("claude", CheckStatus::Ok),
            ("git", CheckStatus::Fail),
            ("gh", CheckStatus::Warn),
            ("codex", CheckStatus::Ok),
            ("gemini", CheckStatus::Ok),
            ("claude-hooks", CheckStatus::Ok),
            ("claude-trust", CheckStatus::Ok),
            ("workspace", CheckStatus::Warn),
        ]
    );
    assert_eq!(
        checks[2].fix.as_deref(),
        Some("run it in the foreground: capi daemon run")
    );
    assert!(checks[4].summary.ends_with("2.1.353 (Claude Code)"));
    let lines = render(&checks);
    assert_eq!(lines.last().unwrap(), "2 problem(s), 4 warning(s)");
}

#[test]
fn a_running_daemon_on_another_build_and_a_stale_backup() {
    let w = world();
    let home = w.root.display().to_string();
    let ch = w.root.join(".captain");
    std::fs::create_dir_all(&ch).unwrap();
    std::fs::set_permissions(&ch, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let env = Env::from_pairs([
        ("HOME", home.as_str()),
        ("PATH", ""),
        ("CAPTAIN_BUILD_HASH", "new"),
    ]);
    let checks = run_checks(&Deps {
        env: &env,
        macos: false,
        exe: "/x/capi".into(),
        exec: &exec_ok,
        probe: &|| true,
        status: &|| Ok(json!({"phase": "ready", "buildHash": "old", "pid": 1, "liveRuns": 0})),
        backups: &|| {
            Ok(
                json!({"dir": "/b", "auto": {"enabled": true, "intervalMinutes": 60},
                    "items": [{"kind": "daily", "at": "2026-12-18T00:00:00.000Z", "path": "/b/d.db"}]}),
            )
        },
        connectors: &|| {
            Ok(
                json!({"items": [{"name": "jira", "state": "error", "lastError": "sign in again"},
                    {"name": "slack", "state": "connected", "lastError": null}]}),
            )
        },
        repos: &|| {
            Ok(json!({"workspace": "/dev/null/nope", "workspaceIsRepo": false, "repos": []}))
        },
        pty: &|| Err("posix_spawnp failed".into()),
        now_ms: captain_daemon::clock::ms_from_iso("2026-12-18T05:00:00.000Z").unwrap(),
    });
    let by = |id: &str| checks.iter().find(|c| c.id == id).unwrap().clone();
    assert_eq!(by("pty").status, CheckStatus::Fail);
    assert_eq!(by("daemon").status, CheckStatus::Warn);
    assert_eq!(
        by("daemon").summary,
        "running build old, but this capi is new"
    );
    // Started by hand: launchd, and with it `daemon restart`, knows nothing of it.
    let fix = by("daemon").fix.unwrap();
    assert!(fix.contains("capi daemon stop"), "{fix}");
    assert_eq!(by("db-backup").status, CheckStatus::Warn);
    assert_eq!(by("db-backup").summary, "last DB backup 5h ago: /b/d.db");
    assert_eq!(by("connectors").status, CheckStatus::Warn);
    assert_eq!(by("connectors").summary, "jira: sign in again");
    assert_eq!(by("home").status, CheckStatus::Warn);
    assert_eq!(by("claude").status, CheckStatus::Fail);
    assert_eq!(by("git").status, CheckStatus::Fail);
    assert_eq!(by("workspace").summary, "/dev/null/nope does not exist");
}

#[test]
fn global_hooks_and_a_broken_claude_json_warn() {
    let w = world();
    std::fs::create_dir_all(w.root.join(".claude")).unwrap();
    std::fs::write(
            w.root.join(".claude/settings.json"),
            r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"say done"}]}],"PermissionRequest":[{"hooks":[{"type":"command","command":"auto-allow.sh"}]}]}}"#,
        )
        .unwrap();
    std::fs::write(w.root.join(".claude.json"), "{not json").unwrap();
    let home = w.root.display().to_string();
    let env = Env::from_pairs([("HOME", home.as_str())]);
    let checks = run_checks(&Deps {
        env: &env,
        macos: false,
        exe: "/x/capi".into(),
        exec: &exec_ok,
        probe: &|| false,
        status: &|| unreachable!(),
        backups: &|| unreachable!(),
        connectors: &|| unreachable!(),
        repos: &|| unreachable!(),
        pty: &|| Ok(()),
        now_ms: 0,
    });
    let hooks = checks.iter().find(|c| c.id == "claude-hooks").unwrap();
    assert_eq!(hooks.status, CheckStatus::Warn);
    assert!(
        hooks.summary.starts_with(
            "2 global hook(s) also run in every Quoll agent (Stop, PermissionRequest)"
        )
    );
    let trust = checks.iter().find(|c| c.id == "claude-trust").unwrap();
    assert_eq!(trust.status, CheckStatus::Warn);
}

#[test]
fn a_real_pty_opens_here() {
    assert_eq!(real_pty(), Ok(()));
}

#[test]
fn git_without_a_name_or_with_a_broken_config_says_so() {
    let env = Env::from_pairs([("HOME", "/h")]);
    let said = |exec: &dyn Fn(&str, &[&str], Duration) -> ExecResult| {
        let d = Deps {
            env: &env,
            macos: true,
            exe: "/x/capi".into(),
            exec,
            probe: &|| false,
            status: &|| unreachable!(),
            backups: &|| unreachable!(),
            connectors: &|| unreachable!(),
            repos: &|| unreachable!(),
            pty: &|| Ok(()),
            now_ms: 0,
        };
        git_check(Some(&PathBuf::from("/bin/git")), &d)
    };
    let fails = |stderr: &str| ExecResult {
        code: 128,
        stdout: String::new(),
        stderr: stderr.into(),
    };
    let c = said(&|p, a, t| match a[0] {
        "var" => fails("fatal: no email was given"),
        _ => exec_ok(p, a, t),
    });
    assert_eq!(c.status, CheckStatus::Warn);
    assert!(c.fix.unwrap().contains("user.email"));
    let c = said(&|_, _, _| fails("fatal: bad config line 1 in file /h/.gitconfig"));
    assert_eq!(c.status, CheckStatus::Fail);
    assert!(c.fix.unwrap().starts_with("correct that"));
    let c = said(&|p, a, t| match a[0] {
        "var" => fails("fatal: bad boolean config value 'maybe' for 'core.autocrlf'"),
        _ => exec_ok(p, a, t),
    });
    assert!(c.summary.contains("maybe"), "{}", c.summary);
    let c = said(&|_, _, _| fails("xcrun: error: invalid active developer path"));
    assert_eq!(c.fix.as_deref(), Some("xcode-select --install"));
}
