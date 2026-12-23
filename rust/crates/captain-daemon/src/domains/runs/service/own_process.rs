//! Which Claude process a hook comes from. Claude starts others by itself (a fork for a side
//! question), and they inherit the run's hooks and id: their session became the run's, so the next
//! daemon resumed one that was gone and the conversation started over (#408), and the end of their
//! turn made a working agent look idle.

use captain_adapters::RawSignal;
use captain_core::Run;
use captain_protocol::HOOK_CLAUDE_PID;
use nix::errno::Errno;
use nix::sys::signal::kill;
use nix::unistd::Pid;

use super::{Runs, lock};

fn alive(pid: i32) -> bool {
    kill(Pid::from_raw(pid), None) != Err(Errno::ESRCH)
}

impl Runs {
    /// Whether another Claude than the run's own sent this hook. The run's own is the first one
    /// heard of, which need not be the process Captain started: `claude` can be a wrapper script.
    pub(super) fn is_from_a_child(&self, run: &Run, raw: &RawSignal) -> bool {
        let RawSignal::Hook { data, .. } = raw else {
            return false;
        };
        // Claude before 2.1.357 may not say it.
        let Some(pid) = data
            .get(HOOK_CLAUDE_PID)
            .and_then(serde_json::Value::as_i64)
            .and_then(|p| i32::try_from(p).ok())
            .filter(|p| *p > 1)
        else {
            return false;
        };
        let mut st = lock(&self.st);
        match st.claude_pids.get(&run.id) {
            Some(own) if *own == pid => false,
            Some(own) if alive(*own) => true,
            _ => {
                st.claude_pids.insert(run.id.clone(), pid);
                false
            }
        }
    }
}
