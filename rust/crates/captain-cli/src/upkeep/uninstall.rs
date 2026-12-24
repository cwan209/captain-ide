//! `capi uninstall` (§7.8): the `LaunchAgent`, the shims install.sh wrote, the installed builds and
//! the pinned Node of a TS install. The data directory (DB, run logs, worktrees, checkpoints) stays
//! unless `--purge`. A file with our shim's name that install.sh did not write is never touched.

use std::path::{Path, PathBuf};
use std::time::Duration;

use captain_protocol::{CaptainError, ErrorCode};
use serde::Serialize;

use super::Env;
use super::desktop_app::{app_path, is_our_app, old_app_path};
use super::foreground;
use super::layout::{CLI_NAME, LEGACY_CLI_NAMES, PRODUCT_CLI_NAME, install_layout, is_our_shim};

pub const UNINSTALL_USAGE: &str = "capi uninstall [--purge] --yes   (preview with --dry-run)";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UninstallPlan {
    /// Paths removed, in order.
    pub remove: Vec<PathBuf>,
    /// Kept on purpose (data), or left because they are not ours.
    pub keep: Vec<String>,
    /// Worktrees under the data directory: agents' uncommitted work goes with `--purge`.
    pub worktrees: Vec<PathBuf>,
    pub launchd: bool,
    /// The daemon running on this home, whoever started it: launchd, a terminal or Captain.app.
    pub daemon_pid: Option<u32>,
}

#[must_use]
pub fn plan_uninstall(env: &Env, purge: bool, macos: bool) -> UninstallPlan {
    let l = install_layout(env);
    let mut remove = Vec::new();
    let mut keep = Vec::new();
    for name in [PRODUCT_CLI_NAME, CLI_NAME]
        .into_iter()
        .chain(LEGACY_CLI_NAMES)
    {
        let p = l.bin_dir.join(name);
        if is_our_shim(&p) {
            remove.push(p);
        } else if p.exists() {
            keep.push(format!("{} (not written by Quoll)", p.display()));
        }
    }
    // Before the builds go: the app is ours only while its build is still installed here.
    let app = app_path(env);
    for app in [old_app_path(&app), app] {
        if is_our_app(&app, &l) {
            remove.push(app);
        } else if app.exists() && !app.is_symlink() {
            keep.push(format!("{} (not this install's)", app.display()));
        }
    }
    let wt = l.home.join("worktrees");
    let mut worktrees: Vec<PathBuf> = std::fs::read_dir(&wt)
        .map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    worktrees.sort();
    if purge {
        if l.home.exists() {
            remove.push(l.home.clone());
        }
    } else {
        for p in [&l.daemon_dir, &l.runtime_dir] {
            if p.exists() {
                remove.push(p.clone());
            }
        }
        if l.home.exists() {
            keep.push(format!(
                "{} (data: DB, run logs, worktrees; --purge removes)",
                l.home.display()
            ));
        }
    }
    UninstallPlan {
        remove,
        keep,
        worktrees,
        launchd: macos,
        daemon_pid: foreground::daemon_pid(&l.home),
    }
}

/// `--purge` deletes the whole home, so it must be a Captain home. An empty `CAPTAIN_HOME` would
/// make every path relative to the working directory, and `/` or the user's home would take
/// everything with it.
pub fn check_purge_home(env: &Env) -> Result<(), CaptainError> {
    let refuse = |why: String| {
        Err(
            CaptainError::new(ErrorCode::Usage, format!("refusing to purge: {why}")).with_hint(
                "set CAPTAIN_HOME to the Quoll home to remove, or uninstall without --purge",
            ),
        )
    };
    if let Some(raw) = env.get("CAPTAIN_HOME") {
        if raw.is_empty() {
            return refuse("CAPTAIN_HOME is empty".into());
        }
        if Path::new(raw).is_relative() {
            return refuse(format!("CAPTAIN_HOME is relative ({raw})"));
        }
    }
    let home = install_layout(env).home;
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let real_home = real(&home);
    if real_home.parent().is_none() {
        return refuse(format!("{} is the root directory", home.display()));
    }
    if let Some(user) = env.get("HOME").filter(|h| !h.is_empty())
        && real_home == real(Path::new(user))
    {
        return refuse(format!("{} is your home directory", home.display()));
    }
    if home.exists() && !home.join("daemon").is_dir() && !home.join("captain.db").is_file() {
        return refuse(format!(
            "{} has no daemon/ or captain.db, so it is not a Quoll home",
            home.display()
        ));
    }
    Ok(())
}

/// What `--dry-run` (or a run without `--yes`) prints.
#[must_use]
pub fn describe(plan: &UninstallPlan, purge: bool) -> Vec<String> {
    let mut out = Vec::new();
    if plan.launchd {
        out.push("would stop the daemon and remove its LaunchAgent".to_owned());
    } else if let Some(pid) = plan.daemon_pid {
        out.push(format!("would stop the daemon (pid {pid})"));
    }
    out.extend(
        plan.remove
            .iter()
            .map(|p| format!("would remove {}", p.display())),
    );
    out.extend(plan.keep.iter().map(|p| format!("would keep   {p}")));
    if plan.remove.is_empty() && !plan.launchd && plan.daemon_pid.is_none() {
        out.push("nothing to remove: Quoll is not installed here".into());
    }
    if purge && !plan.worktrees.is_empty() {
        out.push(format!(
            "WARNING: {} worktree(s) with agents' work would be deleted; commit or push what you want first, then run `git worktree prune` in your repository",
            plan.worktrees.len()
        ));
    }
    out
}

#[must_use]
pub fn confirm_error(plan: &UninstallPlan, purge: bool) -> CaptainError {
    let data = serde_json::to_value(plan).unwrap_or_default();
    CaptainError::new(
        ErrorCode::ConfirmRequired,
        "uninstall removes files and needs --yes",
    )
    .with_hint(format!(
        "the list is what would go; repeat with: {CLI_NAME} uninstall{} --yes",
        if purge { " --purge" } else { "" }
    ))
    .with_data(data)
}

/// Stop a daemon that launchd does not manage (started in a terminal, or by Captain.app when there
/// was no `LaunchAgent`). Once `capi` is gone nothing could stop it, and its agents would go on
/// spending: so while it still runs, nothing is removed.
pub fn stop_daemon(home: &Path, wait: Duration) -> Result<Option<u32>, CaptainError> {
    let Some(pid) = foreground::daemon_pid(home) else {
        return Ok(None);
    };
    match foreground::stop(pid, wait) {
        Ok(foreground::Stopped::Exited(pid)) => Ok(Some(pid)),
        Ok(foreground::Stopped::Stopping(pid)) => Err(CaptainError::new(
            ErrorCode::Conflict,
            format!("captaind (pid {pid}) is still stopping its agents: nothing was removed"),
        )
        .with_hint("run the same command again in a minute")),
        Err(e) => Err(CaptainError::new(
            ErrorCode::Internal,
            format!("kill {pid}: {e}"),
        )),
    }
}

/// rm -r that survives a process still writing into the tree (a daemon that outlived the launchd
/// wait, an agent flushing on exit): "directory not empty" means a file appeared mid-walk, so walk
/// again.
pub fn remove_tree(path: &Path) -> std::io::Result<()> {
    remove_tree_with(path, |p| {
        if p.is_dir() && !p.is_symlink() {
            std::fs::remove_dir_all(p)
        } else {
            std::fs::remove_file(p)
        }
    })
}

pub fn remove_tree_with(
    path: &Path,
    mut remove: impl FnMut(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    const TRIES: u32 = 5;
    for i in 1..=TRIES {
        match remove(path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e)
                if i < TRIES
                    && matches!(
                        e.kind(),
                        std::io::ErrorKind::DirectoryNotEmpty | std::io::ErrorKind::ResourceBusy
                    ) =>
            {
                std::thread::sleep(Duration::from_millis(200 * u64::from(i)));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(home: &Path) -> Env {
        let h = home.display().to_string();
        let c = home.join(".captain").display().to_string();
        Env::from_pairs([("HOME", h.as_str()), ("CAPTAIN_HOME", c.as_str())])
    }

    #[test]
    fn keeps_data_and_foreign_files_unless_purge() {
        let d = tempfile::tempdir().unwrap();
        let h = d.path();
        let bin = h.join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let shim = format!(
            "#!/bin/sh\nCAPTAIN_HOME=\"{0}/.captain\" exec \"{0}/.captain/daemon/current/bin/capi\" \"$@\"\n",
            h.display()
        );
        for name in ["quoll", "capi"] {
            std::fs::write(bin.join(name), &shim).unwrap();
        }
        std::fs::write(bin.join("cap"), "#!/bin/sh\necho someone else's\n").unwrap();
        std::fs::create_dir_all(h.join(".captain/daemon/abc")).unwrap();
        std::fs::create_dir_all(h.join(".captain/worktrees/t1")).unwrap();
        let p = plan_uninstall(&env(h), false, false);
        assert_eq!(
            p.remove,
            vec![
                bin.join("quoll"),
                bin.join("capi"),
                h.join(".captain/daemon")
            ]
        );
        assert_eq!(p.keep.len(), 2);
        assert!(p.keep[0].ends_with("cap (not written by Quoll)"));
        let p = plan_uninstall(&env(h), true, true);
        assert_eq!(
            p.remove,
            vec![bin.join("quoll"), bin.join("capi"), h.join(".captain")]
        );
        assert_eq!(p.worktrees, vec![h.join(".captain/worktrees/t1")]);
        let lines = describe(&p, true);
        assert_eq!(lines[0], "would stop the daemon and remove its LaunchAgent");
        assert!(lines.last().unwrap().starts_with("WARNING: 1 worktree(s)"));
    }

    #[test]
    fn purge_refuses_a_home_that_is_not_captains() {
        let d = tempfile::tempdir().unwrap();
        let h = d.path().display().to_string();
        let refused = |captain: &str| {
            let e = check_purge_home(&Env::from_pairs([
                ("HOME", h.as_str()),
                ("CAPTAIN_HOME", captain),
            ]))
            .unwrap_err();
            assert_eq!(e.code(), ErrorCode::Usage, "{captain}");
        };
        refused("");
        refused("rel/.captain");
        refused("/");
        refused(&h);
        refused(&format!("{h}/"));
        // Something else that exists: no daemon/ and no captain.db.
        std::fs::create_dir_all(d.path().join("docs")).unwrap();
        refused(&format!("{h}/docs"));

        let ok = |captain: &str| {
            check_purge_home(&Env::from_pairs([
                ("HOME", h.as_str()),
                ("CAPTAIN_HOME", captain),
            ]))
            .unwrap();
        };
        std::fs::create_dir_all(d.path().join(".captain/daemon")).unwrap();
        ok(&format!("{h}/.captain"));
        std::fs::create_dir_all(d.path().join("other")).unwrap();
        std::fs::write(d.path().join("other/captain.db"), b"").unwrap();
        ok(&format!("{h}/other"));
        // Nothing there yet: nothing to remove, nothing to refuse.
        ok(&format!("{h}/missing"));
    }

    #[test]
    fn nothing_installed() {
        let d = tempfile::tempdir().unwrap();
        let p = plan_uninstall(&env(d.path()), false, false);
        assert_eq!(
            describe(&p, false),
            ["nothing to remove: Quoll is not installed here"]
        );
        assert_eq!(confirm_error(&p, false).code(), ErrorCode::ConfirmRequired);
    }

    #[test]
    fn remove_retries_a_tree_that_grew_mid_walk() {
        let mut calls = 0;
        remove_tree_with(Path::new("/x"), |_| {
            calls += 1;
            if calls < 3 {
                Err(std::io::Error::from(std::io::ErrorKind::DirectoryNotEmpty))
            } else {
                Ok(())
            }
        })
        .unwrap();
        assert_eq!(calls, 3);
        let e = remove_tree_with(Path::new("/x"), |_| {
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        });
        assert!(e.is_err());
    }
}
