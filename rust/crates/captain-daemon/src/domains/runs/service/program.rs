//! The agent program that is gone for a moment: an update of Claude Code (it updates itself, or
//! `npm install -g`) takes the old one away before the new one is there. A start in that moment
//! failed for good, and with it the check of a subtask and all that waited for it (12/23).

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::Duration;

use captain_adapters::LaunchPlan;
use captain_core::Run;

use super::{Runs, lock};

/// Longer than an update takes to download.
const LONGEST: Duration = Duration::from_secs(180);
const LOOK_EVERY: Duration = Duration::from_millis(500);

/// Whether `program` is there to be run: a path, or a name on `path`.
fn runnable(program: &str, path: &str) -> bool {
    let ok = |p: &Path| {
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if program.contains('/') {
        return ok(Path::new(program));
    }
    std::env::split_paths(path).any(|d| ok(&d.join(program)))
}

impl Runs {
    /// An agent program was started: one that is missing later is being replaced.
    pub(super) fn program_ran(&self, program: &str) {
        let mut st = lock(&self.st);
        if !st.programs.contains(program) {
            st.programs.insert(program.to_owned());
        }
    }

    /// After a start that failed: waits until a program that ran before is back, under this daemon
    /// or, for a session that goes on, under an earlier one. Whether to start it once more.
    pub(super) async fn await_program(&self, run: &Run, plan: &LaunchPlan) -> bool {
        let program = &plan.file;
        if run.resumed_from.is_none() && !lock(&self.st).programs.contains(program) {
            return false;
        }
        let path = plan.env.get("PATH").map_or("", String::as_str);
        let back = async {
            while !runnable(program, path) {
                tokio::time::sleep(LOOK_EVERY).await;
            }
        };
        tracing::warn!(
            run_id = run.id,
            program,
            "an agent did not start; trying again"
        );
        tokio::select! {
            () = back => true,
            () = tokio::time::sleep(LONGEST) => false,
            () = self.rt.shutdown.cancelled() => false,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_a_file_that_may_be_run() {
        let d = tempfile::tempdir().unwrap();
        let (dir, file) = (d.path().display().to_string(), d.path().join("claude"));
        let path = format!("/no/such:{dir}");
        assert!(!runnable("claude", &path));
        std::fs::write(&file, "").unwrap();
        assert!(!runnable("claude", &path));
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(runnable("claude", &path) && runnable(&file.display().to_string(), ""));
        // A link to a build that an update has removed.
        let link = d.path().join("link");
        std::os::unix::fs::symlink(d.path().join("old"), &link).unwrap();
        assert!(!runnable("link", &path));
    }
}
