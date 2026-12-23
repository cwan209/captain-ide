//! `capi doctor` (§7.8): what stops Captain from working on this machine, each with a fix. Order is
//! roughly "can it start" → "is it running" → "is it clean".
//!
//! v2 is one binary, so the TS checks for Node's native modules and node-pty's spawn-helper become
//! "is this binary signed" and "can a pty start a shell here" (`posix_spawn` blocked by an endpoint
//! security tool was the real failure behind them).

use std::path::{Path, PathBuf};
use std::time::Duration;

use captain_protocol::CaptainError;
use serde_json::{Value, json};

use super::checks::{
    Check, CheckStatus, claude_hooks_check, claude_trust_file, claude_version_check, config_check,
    connectors_check, daemon_workspace, db_backup_check, gh_check, git_check, global_claude_hooks,
    home_check, home_length_check, label_taken_check, on_path, path_line, proxy_check, short,
    workspace_check, workspace_closed, workspace_trust_check,
};
use super::desktop_app::{app_check, app_path};
use super::launchd::{label_for, plist_env_value, plist_path, plist_program};
use super::layout::{CLI_NAME, LEGACY_CLI_NAMES, install_layout, installed_build, is_our_shim};
use super::{Env, call_daemon, probe_daemon};
use crate::app::Ctx;
use crate::args::{GlobalOpts, usage};
use crate::output::print_result;

pub const DOCTOR_USAGE: &str = "capi doctor [--json]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecResult {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Everything doctor touches outside the file system, so tests can stand in for it.
pub struct Deps<'a> {
    pub env: &'a Env,
    pub macos: bool,
    /// This binary.
    pub exe: PathBuf,
    pub exec: &'a dyn Fn(&str, &[&str], Duration) -> ExecResult,
    pub probe: &'a dyn Fn() -> bool,
    pub status: &'a dyn Fn() -> Result<Value, CaptainError>,
    pub backups: &'a dyn Fn() -> Result<Value, CaptainError>,
    pub connectors: &'a dyn Fn() -> Result<Value, CaptainError>,
    /// `system.repos`: the workspace the running daemon really has.
    pub repos: &'a dyn Fn() -> Result<Value, CaptainError>,
    /// Opens a pty running `/bin/sh -c 'echo PTY_OK'`; the error says why it could not.
    pub pty: &'a dyn Fn() -> Result<(), String>,
    pub now_ms: i64,
}

fn q(p: &Path) -> String {
    format!("'{}'", p.display())
}

/// Runs every check; never fails.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn run_checks(d: &Deps<'_>) -> Vec<Check> {
    let mut checks = Vec::new();
    let l = install_layout(d.env);
    let home = d
        .env
        .get("HOME")
        .map_or_else(|| PathBuf::from("/"), PathBuf::from);
    let installed = installed_build(&l);
    let label = label_for(&l.home);
    let plist_file = plist_path(d.env, &label);
    let read = || std::fs::read_to_string(&plist_file).ok();
    let mut plist = d.macos.then(read).flatten().unwrap_or_default();
    let taken = label_taken_check(&l.home, &label, &plist);
    if taken.is_some() {
        plist.clear();
    }
    let cli_hash = installed
        .as_ref()
        .map_or_else(|| d.env.build_hash(), |b| b.hash.clone());

    // 1. Install: a build under daemon/current, or a dev binary run from anywhere else.
    let from_install = installed
        .as_ref()
        .is_some_and(|b| d.exe.starts_with(&b.dir) || d.exe.starts_with(&l.current));
    checks.push(match &installed {
        Some(b) if from_install => Check::new(
            "install",
            CheckStatus::Ok,
            format!("build {} in {}", b.hash, b.dir.display()),
        ),
        Some(b) => Check::new(
            "install",
            CheckStatus::Ok,
            format!(
                "dev binary {} (build {} is installed in {})",
                d.exe.display(),
                b.hash,
                b.dir.display()
            ),
        ),
        None => Check::new(
            "install",
            CheckStatus::Warn,
            format!(
                "no installed build under {}; this is a dev binary ({})",
                l.daemon_dir.display(),
                d.exe.display()
            ),
        )
        .fix("install a release with install.sh (see README)"),
    });

    // 2. Signed binary (Apple Silicon refuses unsigned code) and a working pty.
    if d.macos {
        let exe = d.exe.display().to_string();
        let r = (d.exec)("codesign", &["--verify", &exe], Duration::from_secs(5));
        checks.push(if r.code == 0 {
            Check::new("codesign", CheckStatus::Ok, format!("{exe} is signed"))
        } else {
            Check::new(
                "codesign",
                CheckStatus::Fail,
                format!(
                    "Apple Silicon refuses unsigned code: {}",
                    short(r.stderr.trim(), 100)
                ),
            )
            .fix(format!("codesign -s - -f {}", q(&d.exe)))
        });
    }
    checks.push(match (d.pty)() {
        Ok(()) => Check::new("pty", CheckStatus::Ok, "a pty starts a shell"),
        Err(e) => Check::new(
            "pty",
            CheckStatus::Fail,
            format!("opening a pty failed: {}", short(&e, 120)),
        )
        .fix("if the checks above pass, an endpoint security tool may block posix_spawn (ask IT)"),
    });

    // 3. Daemon
    let sock = l.home.join("captaind.sock");
    let err_log = l.home.join("logs").join("captaind.err.log");
    if (d.probe)() {
        match (d.status)() {
            Ok(st) => {
                let phase = st.get("phase").and_then(Value::as_str).unwrap_or("?");
                let hash = st.get("buildHash").and_then(Value::as_str).unwrap_or("?");
                checks.push(if phase == "safe_mode" {
                    Check::new(
                        "daemon",
                        CheckStatus::Fail,
                        "running in safe mode after repeated crashes: nothing is resumed or scheduled",
                    )
                    .fix(format!(
                        "read {}, then {CLI_NAME} daemon restart",
                        err_log.display()
                    ))
                } else if hash != cli_hash {
                    Check::new(
                        "daemon",
                        CheckStatus::Warn,
                        format!("running build {hash}, but this {CLI_NAME} is {cli_hash}"),
                    )
                    .fix(format!("{CLI_NAME} daemon restart (once no run is working)"))
                } else {
                    Check::new(
                        "daemon",
                        CheckStatus::Ok,
                        format!(
                            "running ({phase}, pid {}, {} live runs)",
                            st.get("pid").and_then(Value::as_u64).unwrap_or(0),
                            st.get("liveRuns").and_then(Value::as_u64).unwrap_or(0)
                        ),
                    )
                });
                // A daemon without db.backups (older protocol) skips the check.
                if let Some(c) = (d.backups)()
                    .ok()
                    .and_then(|b| db_backup_check(&b, d.now_ms))
                {
                    checks.push(c);
                }
                checks.extend((d.connectors)().ok().and_then(|l| connectors_check(&l)));
            }
            Err(e) => checks.push(Check::new(
                "daemon",
                CheckStatus::Warn,
                format!("answers but status failed: {e}"),
            )),
        }
    } else if let Some((reason, hint)) = captain_client::start_failure(&l.home) {
        checks.push(
            Check::new(
                "daemon",
                CheckStatus::Fail,
                format!("could not start: {reason}"),
            )
            .fix(hint),
        );
    } else {
        let fix = if let Some(c) = &taken {
            c.fix.clone().unwrap_or_default()
        } else if !d.macos {
            format!("run it in the foreground: {CLI_NAME} daemon run")
        } else if plist.is_empty() {
            format!("{CLI_NAME} daemon install")
        } else {
            format!(
                "{CLI_NAME} daemon start; if it stops again, read {}",
                err_log.display()
            )
        };
        checks.push(
            Check::new(
                "daemon",
                CheckStatus::Fail,
                format!("not running ({})", sock.display()),
            )
            .fix(fix),
        );
    }

    // 4. LaunchAgent
    if let Some(c) = taken {
        checks.push(c);
    } else if d.macos {
        if plist.is_empty() {
            checks.push(
                Check::new(
                    "launchd",
                    CheckStatus::Warn,
                    format!(
                        "no LaunchAgent ({}): the daemon will not start at login",
                        plist_file.display()
                    ),
                )
                .fix(format!("{CLI_NAME} daemon install")),
            );
        } else {
            let program = plist_program(&plist);
            // TS agents ran [node, entry, run]; v2 runs [capi, daemon, run]. Files must exist.
            let files: Vec<&String> = program.iter().filter(|a| a.starts_with('/')).collect();
            let gone: Vec<&str> = files
                .iter()
                .filter(|p| !Path::new(p.as_str()).exists())
                .map(|p| p.as_str())
                .collect();
            let uid = (d.exec)("id", &["-u"], Duration::from_secs(5));
            let target = format!("gui/{}/{label}", uid.stdout.trim());
            let loaded =
                (d.exec)("launchctl", &["print", &target], Duration::from_secs(5)).code == 0;
            checks.push(if !gone.is_empty() {
                Check::new(
                    "launchd",
                    CheckStatus::Fail,
                    format!(
                        "LaunchAgent points at files that are gone: {}",
                        gone.join(", ")
                    ),
                )
                .fix(format!(
                    "{CLI_NAME} daemon install (from the install you want to use)"
                ))
            } else if !loaded {
                Check::new(
                    "launchd",
                    CheckStatus::Warn,
                    format!("{label} is not loaded"),
                )
                .fix(format!("{CLI_NAME} daemon install"))
            } else {
                Check::new(
                    "launchd",
                    CheckStatus::Ok,
                    format!("{label} loaded, runs {}", program.join(" ")),
                )
            });
        }
    }

    checks.extend(proxy_check(d.env, &plist));
    checks.extend(config_check(&l.home));

    // 5. PATH: our command first, nothing else with its name; leftovers of the old name.
    let path_var = d.env.get("PATH");
    let hits = on_path(CLI_NAME, path_var);
    let others: Vec<String> = hits
        .iter()
        .filter(|p| !is_our_shim(p))
        .map(|p| p.display().to_string())
        .collect();
    checks.push(match hits.first() {
        None => {
            let fix = if !from_install {
                format!(
                    "put {} on PATH",
                    d.exe.parent().unwrap_or(Path::new("/")).display()
                )
            } else if path_var
                .unwrap_or("")
                .split(':')
                .any(|p| Path::new(p) == l.bin_dir)
            {
                "run install.sh again".into()
            } else {
                format!(
                    "add {} to PATH: {}",
                    l.bin_dir.display(),
                    path_line(d.env.get("SHELL"))
                )
            };
            Check::new(
                "path",
                if from_install {
                    CheckStatus::Fail
                } else {
                    CheckStatus::Warn
                },
                format!("{CLI_NAME} is not on PATH"),
            )
            .fix(fix)
        }
        Some(first) if from_install && !is_our_shim(first) => Check::new(
            "path",
            CheckStatus::Fail,
            format!(
                "{} comes first on PATH and is not Captain's ({} {CLI_NAME} on PATH)",
                first.display(),
                hits.len()
            ),
        )
        .fix(format!(
            "put {} earlier in PATH, or remove {} if it is stale",
            l.bin_dir.display(),
            first.display()
        )),
        Some(_) if from_install && !others.is_empty() => Check::new(
            "path",
            CheckStatus::Warn,
            format!(
                "other {CLI_NAME} on PATH, shadowed by ours: {}",
                others.join(", ")
            ),
        ),
        Some(first) => Check::new(
            "path",
            CheckStatus::Ok,
            format!("{CLI_NAME} → {}", first.display()),
        ),
    });
    for old in LEGACY_CLI_NAMES {
        let ours: Vec<PathBuf> = on_path(old, path_var)
            .into_iter()
            .filter(|p| is_our_shim(p))
            .collect();
        if !ours.is_empty() {
            let list: Vec<String> = ours.iter().map(|p| p.display().to_string()).collect();
            let quoted: Vec<String> = ours.iter().map(|p| q(p)).collect();
            checks.push(
                Check::new(
                    &format!("path-{old}"),
                    CheckStatus::Warn,
                    format!(
                        "old {old} shim from an earlier install: {} (the command is {CLI_NAME} now)",
                        list.join(", ")
                    ),
                )
                .fix(format!("rm {}", quoted.join(" "))),
            );
        }
    }

    // 6. Claude Code, on the PATH the daemon gives agents.
    let agent_path = plist_env_value(&plist, "PATH");
    let agent_path = agent_path.as_deref().or(path_var);
    checks.push(match on_path("claude", agent_path).first() {
        None => Check::new(
            "claude",
            CheckStatus::Fail,
            format!(
                "claude is not on the daemon's PATH{}",
                if plist.is_empty() {
                    ""
                } else {
                    " (from the LaunchAgent)"
                }
            ),
        )
        .fix(if plist.is_empty() {
            "install Claude Code and sign in: https://docs.claude.com/en/docs/claude-code".to_owned()
        } else {
            format!(
                "{CLI_NAME} daemon install from a shell where `which claude` works (it records PATH)"
            )
        }),
        Some(claude) => {
            let c = claude.display().to_string();
            let v = (d.exec)(&c, &["--version"], Duration::from_secs(10));
            if v.code == 0 {
                claude_version_check(&c, v.stdout.trim().lines().next().unwrap_or(""))
            } else {
                Check::new(
                    "claude",
                    CheckStatus::Fail,
                    format!("{c} --version failed: {}", short(v.stderr.trim(), 70)),
                )
            }
        }
    });

    checks.push(git_check(on_path("git", agent_path).first(), d));
    checks.push(gh_check(on_path("gh", agent_path).first(), d));

    // 7. Global Claude hooks that also run inside agents, and ~/.claude.json for worktree trust.
    // Claude Code moves both into $CLAUDE_CONFIG_DIR when it is set.
    let claude_dir = d.env.get("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty());
    let claude_json = claude_dir
        .map_or_else(|| home.clone(), PathBuf::from)
        .join(".claude.json");
    checks.push(claude_hooks_check(&global_claude_hooks(
        &claude_dir.map_or_else(|| home.join(".claude"), PathBuf::from),
    )));
    checks.push(claude_trust_file(&claude_json));

    // 8. Workspace and the data directory.
    let ws = plist_env_value(&plist, "CAPTAIN_WORKSPACE");
    let ws = daemon_workspace(d).or(ws);
    let ws = ws.as_deref().or_else(|| d.env.get("CAPTAIN_WORKSPACE"));
    checks.push(workspace_closed(d).unwrap_or_else(|| workspace_check(ws, d.macos)));
    checks.extend(workspace_trust_check(&claude_json, ws));
    checks.extend(home_check(&l.home));
    checks.extend(home_length_check(&l.home, d.macos));
    if d.macos
        && let Some(c) = app_check(
            &app_path(d.env),
            installed.as_ref().map(|b| b.hash.as_str()),
        )
    {
        checks.push(c);
    }
    checks
}

fn real_exec(file: &str, args: &[&str], timeout: Duration) -> ExecResult {
    use std::process::{Command, Stdio};
    let child = Command::new(file)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            return ExecResult {
                code: 127,
                stdout: String::new(),
                stderr: e.to_string(),
            };
        }
    };
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                break;
            }
        }
    }
    match child.wait_with_output() {
        Ok(o) => ExecResult {
            code: o.status.code().unwrap_or(1),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        },
        Err(e) => ExecResult {
            code: 1,
            stdout: String::new(),
            stderr: e.to_string(),
        },
    }
}

impl std::fmt::Debug for Deps<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Deps")
            .field("macos", &self.macos)
            .field("exe", &self.exe)
            .finish_non_exhaustive()
    }
}

/// A shell in a real pty, through the same crate the multiplexer uses.
fn real_pty() -> Result<(), String> {
    use portable_pty::{CommandBuilder, PtySize, native_pty_system};
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|e| format!("openpty: {e}"))?;
    let mut cmd = CommandBuilder::new("/bin/sh");
    cmd.args(["-c", "echo PTY_OK"]);
    cmd.env("PATH", "/usr/bin:/bin");
    let mut child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| format!("spawn: {e}"))?;
    drop(pair.slave);
    let mut reader = pair
        .master
        .try_clone_reader()
        .map_err(|e| format!("reader: {e}"))?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let mut buf = [0u8; 1024];
        while let Ok(n) = std::io::Read::read(&mut reader, &mut buf) {
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
            if out.windows(6).any(|w| w == b"PTY_OK") {
                break;
            }
        }
        let _ = tx.send(out);
    });
    let out = rx
        .recv_timeout(Duration::from_secs(10))
        .map_err(|_| "pty timed out".to_owned())?;
    let _ = child.kill();
    if out.windows(6).any(|w| w == b"PTY_OK") {
        Ok(())
    } else {
        Err(format!(
            "no output from the shell: {:?}",
            String::from_utf8_lossy(&out)
        ))
    }
}

fn mark(s: CheckStatus) -> &'static str {
    match s {
        CheckStatus::Ok => "✓",
        CheckStatus::Warn => "!",
        CheckStatus::Fail => "✗",
        CheckStatus::Skip => "-",
    }
}

/// Human lines for the checks, as TS printed them.
#[must_use]
pub fn render(checks: &[Check]) -> Vec<String> {
    let w = checks.iter().map(|c| c.id.len()).max().unwrap_or(0);
    let mut out = Vec::new();
    for c in checks {
        out.push(format!("{} {:w$}  {}", mark(c.status), c.id, c.summary));
        if let Some(fix) = &c.fix
            && c.status != CheckStatus::Ok
        {
            out.push(format!("  {}  fix: {fix}", " ".repeat(w)));
        }
    }
    let failed = checks
        .iter()
        .filter(|c| c.status == CheckStatus::Fail)
        .count();
    let warned = checks
        .iter()
        .filter(|c| c.status == CheckStatus::Warn)
        .count();
    out.push(if failed == 0 && warned == 0 {
        "all good".into()
    } else {
        format!("{failed} problem(s), {warned} warning(s)")
    });
    out
}

/// `capi doctor`: exit 0 when nothing failed (warnings allowed), 1 otherwise.
pub fn run(args: &[String], ctx: &mut Ctx<'_>, g: &GlobalOpts) -> Result<i32, CaptainError> {
    if !args.is_empty() {
        return Err(usage("doctor takes no arguments").with_hint(DOCTOR_USAGE));
    }
    let env = ctx.env.clone();
    let exe = std::env::current_exe().unwrap_or_default();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    let checks = run_checks(&Deps {
        env: &env,
        macos: cfg!(target_os = "macos"),
        exe,
        exec: &real_exec,
        probe: &|| probe_daemon(&env),
        status: &|| call_daemon(&env, "system.status", &json!({})),
        backups: &|| call_daemon(&env, "db.backups", &json!({})),
        connectors: &|| call_daemon(&env, "connector.list", &json!({})),
        repos: &|| call_daemon(&env, "system.repos", &json!({})),
        pty: &real_pty,
        now_ms,
    });
    let failed = checks.iter().any(|c| c.status == CheckStatus::Fail);
    if g.json {
        print_result(
            ctx.out,
            &json!({ "ok": !failed, "checks": checks }),
            true,
            None,
        );
    } else {
        for line in render(&checks) {
            let _ = writeln!(ctx.out, "{line}");
        }
    }
    Ok(i32::from(failed))
}

#[cfg(test)]
mod tests {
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
        std::fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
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
            repos: &|| Ok(json!({"workspace": "/nope", "workspaceIsRepo": false, "repos": []})),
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
        assert_eq!(by("db-backup").status, CheckStatus::Warn);
        assert_eq!(by("db-backup").summary, "last DB backup 5h ago: /b/d.db");
        assert_eq!(by("connectors").status, CheckStatus::Warn);
        assert_eq!(by("connectors").summary, "jira: sign in again");
        assert_eq!(by("home").status, CheckStatus::Warn);
        assert_eq!(by("claude").status, CheckStatus::Fail);
        assert_eq!(by("git").status, CheckStatus::Fail);
        assert_eq!(by("workspace").summary, "/nope does not exist");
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
        assert!(hooks.summary.starts_with(
            "2 global hook(s) also run in every Captain agent (Stop, PermissionRequest)"
        ));
        let trust = checks.iter().find(|c| c.id == "claude-trust").unwrap();
        assert_eq!(trust.status, CheckStatus::Warn);
    }

    #[test]
    fn a_real_pty_opens_here() {
        assert_eq!(real_pty(), Ok(()));
    }
}
