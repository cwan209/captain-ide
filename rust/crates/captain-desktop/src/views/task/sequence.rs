//! Runs a menu action's calls one after another (stop the runs, then delete; reopen, then start):
//! the next call goes only after the one before succeeded. Platform-free: the page sends each
//! [`Sequence::next`] call through the store and feeds the answer back to [`Sequence::answer`].

use captain_protocol::CaptainError;

use super::menu::calls::Call;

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
        "run.stop" => "停不下 run",
        "run.start" => "启动不了",
        "task.update" => "改不了",
        "task.delete" => "删不了",
        "task.archive" => "归档不了",
        "task.verify" => "验收开始不了",
        "task.create" => "加不了子任务",
        "task.move" => "移不了",
        "task.addDep" | "task.removeDep" => "改不了依赖",
        _ => "没做成",
    };
    // A stale write: someone (an agent, another window) changed the task since it was read.
    // core `cas_load`: "task t_… is at version 5, not 4".
    if msg.contains(" is at version ") {
        return format!("{what}：任务刚被别处改过，看一眼最新内容再试");
    }
    format!("{what}：{msg}")
}

#[cfg(test)]
mod tests;
