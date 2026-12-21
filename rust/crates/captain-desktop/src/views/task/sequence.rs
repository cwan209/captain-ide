//! Runs a menu action's calls one after another (stop the runs, then delete; reopen, then start):
//! the next call goes only after the one before succeeded. Platform-free: the page sends each
//! [`Sequence::next`] call through the store and feeds the answer back to [`Sequence::answer`].

use captain_protocol::CaptainError;

use super::menu::calls::Call;
use crate::{t, tf};

/// What the page shows after an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Send [`Sequence::next`] now.
    More,
    /// All done: the last call's success notice (may be empty).
    Done(String),
    /// A call failed; the rest were not sent.
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct Sequence {
    calls: Vec<Call>,
    at: usize,
    /// The last non-empty success notice so far.
    notice: String,
}

impl Sequence {
    #[must_use]
    pub const fn new(calls: Vec<Call>) -> Self {
        Self {
            calls,
            at: 0,
            notice: String::new(),
        }
    }

    /// The call to send now, if any is left.
    #[must_use]
    pub fn next(&self) -> Option<&Call> {
        self.calls.get(self.at)
    }

    /// The answer to the call [`Sequence::next`] gave.
    pub fn answer(&mut self, result: Result<(), &CaptainError>) -> Step {
        let Some(call) = self.calls.get(self.at) else {
            return Step::Done(self.notice.clone());
        };
        let ok = match result {
            Ok(()) => true,
            Err(e) => call.tolerate.is_some_and(|t| e.body.message.contains(t)),
        };
        if !ok {
            let msg = result
                .err()
                .map_or_else(String::new, |e| e.body.message.clone());
            self.at = self.calls.len();
            return Step::Failed(failure(call, &msg));
        }
        if !call.ok.is_empty() {
            self.notice.clone_from(&call.ok);
        }
        self.at += 1;
        if self.at < self.calls.len() {
            Step::More
        } else {
            Step::Done(self.notice.clone())
        }
    }
}

/// The failure in the person's words: what was being done, then the daemon's reason.
fn failure(call: &Call, msg: &str) -> String {
    let what = match call.method {
        "run.stop" => t!("停不下运行", "Couldn't stop the run"),
        "run.send" => t!("消息没发出去", "Couldn't send the message"),
        "run.start" => t!("启动不了", "Couldn't start"),
        "task.update" => t!("改不了", "Couldn't change"),
        "task.delete" => t!("删不了", "Couldn't delete"),
        "task.archive" => t!("归档不了", "Couldn't archive"),
        "task.verify" => t!("验收开始不了", "Couldn't start verification"),
        "task.create" => t!("加不了子任务", "Couldn't add the subtask"),
        "task.move" => t!("移不了", "Couldn't move"),
        "task.addDep" | "task.removeDep" => t!("改不了依赖", "Couldn't change the dependency"),
        _ => t!("没做成", "Didn't work"),
    };
    // A stale write: someone (an agent, another window) changed the task since it was read.
    // core `cas_load`: "task t_… is at version 5, not 4".
    if msg.contains(" is at version ") {
        return tf!(
            "{what}：任务刚被别处改过，看一眼最新内容再试",
            "{what}: the task was just changed elsewhere; look at the latest version and try again"
        );
    }
    tf!("{what}：{msg}", "{what}: {msg}")
}

#[cfg(test)]
mod tests;
