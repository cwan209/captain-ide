//! Keeping an install healthy (TECH_DESIGN §7.1, §7.8): `capi daemon install|start|stop|restart|
//! status|logs|uninstall` (the user `LaunchAgent`), `capi self-update`, `capi uninstall` and
//! `capi doctor`. They run in the person's terminal and work without a daemon, so none of them is
//! a protocol method.

pub mod checks;
pub mod desktop_app;
pub mod doctor;
pub mod foreground;
pub mod job;
pub mod launchd;
pub mod layout;
pub mod self_update;
pub mod uninstall;

use std::io::Write;
use std::time::Duration;

use captain_client::{CallOptions, ClientOptions, Connection};
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

pub use captain_client::Env;

use crate::app::Ctx;
use crate::args::{GlobalOpts, usage};
use crate::output::print_result;

fn say(out: &mut dyn Write, line: &str) {
    let _ = writeln!(out, "{line}");
}

/// Is a daemon answering on this home's socket? Any welcome or reject to a hello means yes. One that
/// is busy gets some time: `capi update` would take it for gone and restart it under its agents.
#[must_use]
pub fn probe_daemon(env: &Env) -> bool {
    let Ok(mut opts) = ClientOptions::from_env(env) else {
        return false;
    };
    opts.connect_timeout = Duration::from_secs(10);
    match Connection::connect(&opts) {
        Ok(_) => true,
        // Refused with a protocol error: something speaks Captain there.
        Err(e) => !matches!(e.code(), ErrorCode::DaemonUnavailable | ErrorCode::Timeout),
    }
}

/// One call to the daemon this environment points at.
pub fn call_daemon(env: &Env, method: &str, params: &Value) -> Result<Value, CaptainError> {
    let conn = Connection::connect(&ClientOptions::from_env(env)?.patient())?;
    conn.call(method, params, &CallOptions::default())
}

/// Runs an update would interrupt, 0 when no daemon answers (it then has nothing to interrupt).
///
/// Not `system.status`'s `liveRuns`: that counts Captain's own session, which stays open all day,
/// so an update that waited for 0 was refused forever (Luke 12/22).
#[must_use]
pub fn live_runs(env: &Env) -> usize {
    if !probe_daemon(env) {
        return 0;
    }
    call_daemon(env, "run.list", &json!({"live": true, "limit": 500}))
        .map_or(0, |page| interrupted_by_update(&page))
}

/// Captain at its prompt loses nothing in a restart: the daemon resumes its session. Answering, it
/// counts like any other run.
fn interrupted_by_update(page: &Value) -> usize {
    let idle_captain = |r: &Value| {
        r.get("role").and_then(Value::as_str) == Some("captain")
            && r.get("state").and_then(Value::as_str) == Some("idle")
    };
    page.get("items")
        .and_then(Value::as_array)
        .map_or(0, |runs| runs.iter().filter(|r| !idle_captain(r)).count())
}

pub const DAEMON_USAGE: &str =
    "capi daemon run | install | uninstall | start | stop | restart | status | logs";

/// `capi daemon <verb>` other than `run`. Exit codes as TS: 0 ok, 1 launchctl failed, 2 usage,
/// 6 not running.
#[allow(clippy::too_many_lines)] // one arm per verb, as TS
pub fn daemon_verb(verb: &str, ctx: &mut Ctx<'_>, g: &GlobalOpts) -> Result<i32, CaptainError> {
    let l = layout::install_layout(&ctx.env);
    let sock = l.home.join("captaind.sock");
    if verb == "status" {
        let alive = probe_daemon(&ctx.env);
        if g.json {
            let data = json!({"running": alive, "socket": sock.display().to_string()});
            print_result(ctx.out, &data, true, None);
            return Ok(if alive { 0 } else { 6 });
        }
        say(
            ctx.out,
            &format!(
                "captaind is {}running ({})",
                if alive { "" } else { "not " },
                sock.display()
            ),
        );
        if !alive && let Some((reason, hint)) = captain_client::start_failure(&l.home) {
            say(ctx.out, &format!("it could not start: {reason}"));
            say(ctx.out, &hint);
        }
        return Ok(if alive { 0 } else { 6 });
    }
    if verb == "logs" {
        let f = l.home.join("logs").join("captaind.err.log");
        let text = std::fs::read_to_string(&f)
            .map_err(|e| CaptainError::new(ErrorCode::NotFound, format!("{}: {e}", f.display())))?;
        let lines: Vec<&str> = text.lines().collect();
        for line in &lines[lines.len().saturating_sub(200)..] {
            say(ctx.out, line);
        }
        return Ok(0);
    }
    if let "check" | "check-home" = verb {
        return install_check(&l.home, &ctx.env, verb == "check");
    }
    if verb == "stop"
        && let Some(code) = stop_foreground(&l.home, ctx)?
    {
        return Ok(code);
    }
    if !cfg!(target_os = "macos") {
        say(
            ctx.out,
            &format!("capi daemon {verb} manages a launchd LaunchAgent and only works on macOS."),
        );
        say(
            ctx.out,
            "Run the daemon in the foreground instead: capi daemon run",
        );
        return Ok(2);
    }
    let label = launchd::label_for(&l.home);
    let domain = format!("gui/{}", current_uid());
    let target = format!("{domain}/{label}");
    let plist = launchd::plist_path(&ctx.env, &label);
    // Whatever the verb, it would act on the other home's daemon.
    if let Some(other) = other_home_of(&l.home, &target, &plist) {
        return Err(job::refuse(&label, &other));
    }
    match verb {
        "install" => {
            let logs = l.home.join("logs");
            if let Some(dir) = plist.parent() {
                std::fs::create_dir_all(dir).map_err(|e| {
                    CaptainError::new(ErrorCode::Internal, format!("{}: {e}", dir.display()))
                })?;
            }
            private_dir(&logs)?;
            // Re-installing without --workspace keeps the workspace (and other daemon settings)
            // set before. Build hash and capi path always come from this install.
            let before = std::fs::read_to_string(&plist).unwrap_or_default();
            let exe = std::env::current_exe()
                .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("own path: {e}")))?;
            let content = launchd::build_plist(&launchd::PlistInput {
                label: label.clone(),
                program: vec![exe.display().to_string(), "daemon".into(), "run".into()],
                home: l.home.clone(),
                logs_dir: logs,
                // launchd's default PATH lacks claude, Homebrew git…; agents inherit this one.
                path: launchd::path_keeping(&ctx.env, &before),
                extra_env: launchd::plist_extra_env(&ctx.env, &before),
            });
            launchd::write_plist(&plist, &content).map_err(|e| {
                CaptainError::new(ErrorCode::Internal, format!("{}: {e}", plist.display()))
            })?;
            // "not loaded" is expected when nothing was installed. Between this bootout and the
            // bootstrap nothing serves the socket, and an open Captain.app runs `capi daemon start`,
            // which loads this same (new) plist: [`launchd::bootstrap`] counts that as done once
            // the job runs a daemon other than the one booted out here.
            launchd::finish_despite_signals()
                .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("signals: {e}")))?;
            let old_pid = launchd::job_pid(&launchd::launchctl(&["print", &target]).1);
            let _ = launchd::launchctl(&["bootout", &target]);
            let _ = launchd::wait_until_unloaded(&target, old_pid, 50, Duration::from_millis(100));
            let plist_s = plist.display().to_string();
            let r = launchd::bootstrap(
                &launchd::launchctl,
                &domain,
                &target,
                &plist_s,
                old_pid,
                Duration::from_millis(500),
            );
            say(
                ctx.out,
                &if r.0 {
                    format!("installed {plist_s} and started {label}")
                } else {
                    format!("launchctl bootstrap failed: {}", r.1.trim())
                },
            );
            if launchd::plist_env_value(&content, "CAPTAIN_WORKSPACE").is_none() {
                say(ctx.out, NO_WORKSPACE);
            }
            Ok(i32::from(!r.0))
        }
        "uninstall" => {
            // "not loaded" is expected when nothing was installed.
            let before = std::fs::read_to_string(&plist).unwrap_or_default();
            let _ = launchd::launchctl(&["bootout", &target]);
            // The daemon is still shutting down (stopping agents, writing captain-resume.json);
            // callers delete its home next, so wait until the job is gone.
            let _ = launchd::wait_until_unloaded(&target, None, 150, Duration::from_millis(100));
            let _ = std::fs::remove_file(&plist);
            say(ctx.out, &format!("removed {label}"));
            // The plist was the only place that knew it.
            if let Some(ws) = launchd::plist_env_value(&before, "CAPTAIN_WORKSPACE") {
                say(ctx.out, &format!("its workspace was {ws}"));
            }
            Ok(0)
        }
        "start" | "restart" => {
            let mut args = vec!["kickstart"];
            if verb == "restart" {
                args.push("-k");
            }
            args.push(&target);
            let mut r = launchd::launchctl(&args);
            // Installed but not loaded: mid `daemon install` (an upgrade), or a login that did not
            // load it. Load it rather than report "Could not find service", which makes
            // Captain.app run a daemon of its own, outside launchd and without its PATH and
            // settings, which an upgrade's daemon then finds in place and exits for.
            // Loaded by the time kickstart failed (an install's bootstrap landed in between):
            // RunAtLoad starts it, so that is a start too.
            let not_loaded = !r.0 && r.1.contains(job::NO_SERVICE);
            if not_loaded && !plist.exists() {
                return Err(CaptainError::new(
                    ErrorCode::NotFound,
                    format!(
                        "{} {label}: this home is not set up to start at login",
                        job::NO_SERVICE
                    ),
                )
                .with_hint("CAPTAIN_WORKSPACE=<your repositories> capi daemon install"));
            }
            let unknown = not_loaded;
            if unknown && launchd::launchctl(&["print", &target]).0 {
                r = (true, format!("{label} was loaded meanwhile"));
            } else if unknown {
                r = launchd::bootstrap(
                    &launchd::launchctl,
                    &domain,
                    &target,
                    &plist.display().to_string(),
                    None,
                    Duration::from_millis(500),
                );
            }
            say(
                ctx.out,
                &if r.0 {
                    format!(
                        "{} {label}",
                        if verb == "start" {
                            "started"
                        } else {
                            "restarted"
                        }
                    )
                } else {
                    r.1.trim().to_owned()
                },
            );
            Ok(i32::from(!r.0))
        }
        "stop" => {
            // SIGTERM → clean exit 0 → KeepAlive leaves it stopped until the next start or login.
            let r = launchd::launchctl(&["kill", "SIGTERM", &target]);
            say(
                ctx.out,
                &if r.0 {
                    format!("stopped {label}")
                } else {
                    r.1.trim().to_owned()
                },
            );
            Ok(i32::from(!r.0))
        }
        _ => Err(usage(format!("unknown daemon command {verb}")).with_hint(DAEMON_USAGE)),
    }
}

/// `capi daemon check`: install.sh asks the new build before it changes anything, so it is in no
/// usage text. An install refused only at its end had already taken over `capi` and Captain.app.
/// `check-home` is for an install that leaves launchd alone.
fn install_check(home: &std::path::Path, env: &Env, launchd: bool) -> Result<i32, CaptainError> {
    if let Some(c) = checks::home_length_check(home, cfg!(target_os = "macos")) {
        let e = CaptainError::new(ErrorCode::Validation, c.summary);
        return Err(e.with_hint(c.fix.unwrap_or_default()));
    }
    if launchd && cfg!(target_os = "macos") {
        let label = launchd::label_for(home);
        let target = format!("gui/{}/{label}", current_uid());
        if let Some(other) = other_home_of(home, &target, &launchd::plist_path(env, &label)) {
            return Err(job::refuse(&label, &other));
        }
    }
    Ok(0)
}

const NO_WORKSPACE: &str = "no workspace is set, so Captain finds no repositories. Set it with: CAPTAIN_WORKSPACE=<a repository, or the folder they are in> capi daemon install";

fn other_home_of(
    home: &std::path::Path,
    target: &str,
    plist: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let (loaded, print) = launchd::launchctl(&["print", target]);
    let file = std::fs::read_to_string(plist).unwrap_or_default();
    job::other_home(home, if loaded { &print } else { "" }, &file)
}

/// `capi daemon stop` by the daemon's pid file: a foreground daemon, or launchd's (a SIGTERM exits
/// it with 0, and `KeepAlive` leaves it stopped, as `launchctl kill` does). `None`: a daemon answers
/// but no pid file names it (one started before pid files), so on macOS launchd is asked as before.
fn stop_foreground(home: &std::path::Path, ctx: &mut Ctx<'_>) -> Result<Option<i32>, CaptainError> {
    let Some(pid) = foreground::daemon_pid(home) else {
        if !probe_daemon(&ctx.env) {
            say(
                ctx.out,
                &format!("captaind is not running ({})", home.display()),
            );
            return Ok(Some(6));
        }
        return Ok(None);
    };
    let r = foreground::stop(pid, Duration::from_secs(30))
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("kill {pid}: {e}")))?;
    say(
        ctx.out,
        &match r {
            foreground::Stopped::Exited(_) => format!("stopped captaind (pid {pid})"),
            foreground::Stopped::Stopping(_) => {
                format!("sent SIGTERM to captaind (pid {pid}); it is still stopping its agents")
            }
        },
    );
    Ok(Some(0))
}

/// The uid launchd's `gui/<uid>` domain is named after.
/// The daemon's logs hold what agents printed: 0700 as TS made them, and as the daemon makes
/// its home.
fn private_dir(dir: &std::path::Path) -> Result<(), CaptainError> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("{}: {e}", dir.display())))
}

fn current_uid() -> String {
    std::process::Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "501".into())
}

/// `capi upgrade` (and its old name `capi self-update`).
pub fn run_self_update(
    args: &[String],
    ctx: &mut Ctx<'_>,
    g: &GlobalOpts,
) -> Result<i32, CaptainError> {
    let opts = self_update::parse(args)?;
    let env = ctx.env.clone();
    let out = &mut *ctx.out;
    let mut print = |line: &str| say(out, line);
    let live = || live_runs(&env);
    self_update::run(
        &opts,
        &mut self_update::Deps {
            env: &env,
            fetch: &self_update::Https,
            live_runs: &live,
            macos: cfg!(target_os = "macos"),
            dry_run: g.dry_run,
            say: &mut print,
        },
    )?;
    Ok(0)
}

/// `capi uninstall [--purge]`: needs `--yes`; `--dry-run` shows the plan.
pub fn run_uninstall(
    args: &[String],
    ctx: &mut Ctx<'_>,
    g: &GlobalOpts,
) -> Result<i32, CaptainError> {
    layout::refuse_for_agents(&ctx.env, "uninstall")?;
    let mut purge = false;
    for a in args {
        if a == "--purge" {
            purge = true;
        } else {
            return Err(usage(format!("unknown option {a}")).with_hint(uninstall::UNINSTALL_USAGE));
        }
    }
    if purge {
        uninstall::check_purge_home(&ctx.env)?;
    }
    let mut plan = uninstall::plan_uninstall(&ctx.env, purge, cfg!(target_os = "macos"));
    if plan.launchd {
        // Another home's daemon under our label goes on running: this one never was launchd's.
        let home = layout::install_layout(&ctx.env).home;
        let label = launchd::label_for(&home);
        let target = format!("gui/{}/{label}", current_uid());
        let plist = launchd::plist_path(&ctx.env, &label);
        plan.launchd = other_home_of(&home, &target, &plist).is_none();
    }
    if g.json && (g.dry_run || !g.yes) {
        if !g.dry_run {
            return Err(uninstall::confirm_error(&plan, purge));
        }
        let data = serde_json::to_value(&plan).unwrap_or_default();
        print_result(ctx.out, &data, true, None);
        return Ok(0);
    }
    if g.dry_run || !g.yes {
        for line in uninstall::describe(&plan, purge) {
            say(ctx.out, &line);
        }
        if g.dry_run {
            return Ok(0);
        }
        return Err(uninstall::confirm_error(&plan, purge));
    }
    if plan.launchd {
        // Stops the daemon too: bootout sends SIGTERM and unloads it.
        daemon_verb("uninstall", ctx, g)?;
    }
    let home = layout::install_layout(&ctx.env).home;
    if let Some(pid) = uninstall::stop_daemon(&home, Duration::from_secs(60))? {
        say(ctx.out, &format!("stopped captaind (pid {pid})"));
    }
    for p in &plan.remove {
        uninstall::remove_tree(p)
            .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("{}: {e}", p.display())))?;
        say(ctx.out, &format!("removed {}", p.display()));
    }
    for p in &plan.keep {
        // `--purge` needs a capi, and that is what just went.
        let p = p.replace(
            "; --purge removes)",
            "; delete the folder when you do not need it)",
        );
        say(ctx.out, &format!("kept    {p}"));
    }
    say(ctx.out, "Captain is uninstalled");
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn logs_dir_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("home/logs");
        private_dir(&logs).unwrap();
        let mode = std::fs::metadata(&logs).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[test]
    fn an_update_waits_for_agents_but_not_for_an_idle_captain() {
        let count = |runs: Value| interrupted_by_update(&json!({ "items": runs }));
        let run = |role: &str, state: &str| json!({"role": role, "state": state});
        assert_eq!(count(json!([])), 0);
        assert_eq!(count(json!([run("captain", "idle")])), 0);
        assert_eq!(count(json!([run("captain", "working")])), 1);
        assert_eq!(
            count(json!([
                run("captain", "idle"),
                run("worker", "idle"),
                run("leader", "working")
            ])),
            2
        );
    }
}
