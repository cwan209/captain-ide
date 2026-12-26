//! The check of work where a mistake costs a lot: a task marked for a check of its own (files that can
//! be lost, private data, sign-in, money), and the last check of a tree that has one. It runs on a
//! stronger model, and passes only once it made things go wrong. The checks of a photo library ran on
//! the cheapest model and passed all; one locked file stopped a whole move, in 5 of 12 cases with no
//! way on or back, and no check had tried one (real Claude, 12/26).

use std::collections::HashSet;

use captain_core::{Core, Run, RunRole, Task, TaskIntent, TaskNode, TaskVerify, VerdictResult};
use captain_protocol::{CaptainError, ErrorCode};

use super::{RecordParams, Verify, only_merged};
use crate::domains::verify::careful_model;

/// The check of a sign-in took 22 seconds and only read the code (real Claude, 12/25).
const ALONE: &str = "## Why this task is checked by itself\n\nMost subtasks are finished by their tests. This one was marked because a mistake in it costs a lot, so reading the code and seeing its tests pass is not enough. Start it and try it the way it is meant to be used. Then make it go wrong on purpose.";

const WHOLE: &str = "## A mistake here costs a lot\n\nThis work can lose or show somebody's things. The parts below were marked for that, and at most tried alone. Try them once more in the finished program, the way the person meets them: make it go wrong on purpose, and see what the person is told and what they can still do.";

const LOCK: &str = if cfg!(target_os = "macos") {
    "a file locked in Finder (`chflags uchg`), a folder nobody may write to (`chmod a-w`)"
} else {
    "a file and a folder nobody may write to (`chmod a-w`)"
};

/// Fewer than these say little; more would make a small task's check dear.
const LEAST: usize = 3;
const TRIED: &str = "tried ";

/// What is marked at or below `task`: the reason for a careful check. Empty for any other.
pub(super) fn marked(c: &Core, task: &Task) -> Result<Vec<Task>, CaptainError> {
    let own = |t: &Task| t.verify == Some(TaskVerify::Own);
    let nodes = c.task_nodes()?;
    let mut out: Vec<Task> = own(task).then(|| task.clone()).into_iter().collect();
    let mut above = vec![task.id.clone()];
    while let Some(id) = above.pop() {
        let mut kids: Vec<&TaskNode> = nodes
            .values()
            .filter(|n| n.task.parent_id.as_ref() == Some(&id))
            .filter(|n| n.task.intent != TaskIntent::Cancelled && n.task.archived_at.is_none())
            .collect();
        kids.sort_by(|a, b| a.task.created_at.cmp(&b.task.created_at));
        for n in kids {
            if own(&n.task) {
                out.push(n.task.clone());
            }
            above.push(n.task.id.clone());
        }
    }
    Ok(out)
}

fn how() -> String {
    format!(
        "Take the cases that fit this work, the worst first, and at least {LEAST}:\n\
- It moves, changes or deletes files or records: {LOCK}, a name that is taken, a file that changed or went away after it was listed, no room left, the program stopped half-way (stop only what you started). Put the bad one in the middle of several: the others after it must still get done. Try it on every way the program has: each of its actions, within one disk and to another one (a disk image does), in the folder it takes from and in the one it puts into. What holds on one way says nothing of the others.\n\
- It holds private data, or some may do more than others: ask for each address or command without signing in, as another person, and after access was taken away; look for what an error, a log or a link gives away.\n\
- It takes orders, money or a sign-in: the same thing sent twice, a wrong password many times, broken input, a step that fails after another one is done.\n\n\
After each, go on and undo, too, where the program offers it, and look at the things themselves, not only at the message: is anything lost, overwritten, there twice or shown to somebody who may not see it? Does the person learn what is wrong? Can they go on, and can they go back? A test of the repository counts as one try only when you read what it does and saw it pass. Use made-up data only, under `$TMPDIR`, in a copy of any database, and nothing outside this computer; take the locks off again when you are done.\n\n\
Under Details write a line for each, at least {LEAST}, also when all criteria hold (`Tried`, `held`, `fault` and `accepted` stay English): `Tried <what you made go wrong>: <held | fault>, <what happened>`. It is a fault when something is lost, overwritten or shown to the wrong person, or when the person is stuck: one bad file stops all the others, or there is no way on or no way back. That counts although no criterion names it: record partial, one criterion less than the ones that hold, with a line `- [fail] <what goes wrong>: <what happens>`. A message that could be clearer is a note, no fault. What the person accepted in words quoted in this brief is `accepted`."
    )
}

fn section(task: &Task, marked: &[Task]) -> String {
    let below: Vec<String> = marked
        .iter()
        .filter(|t| t.id != task.id)
        .map(|t| format!("- {}", t.title))
        .collect();
    match (marked.is_empty(), below.is_empty()) {
        (true, _) => String::new(),
        (false, true) => format!("{ALONE}\n\n{}", how()),
        (false, false) => format!("{WHOLE}\n\n{}\n\n{}", below.join("\n"), how()),
    }
}

/// The lines on what was tried, in lower case, each once.
fn tried(summary: &str) -> HashSet<String> {
    summary
        .lines()
        .map(|l| {
            l.replace(['`', '*'], "")
                .trim_start_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|l| l.starts_with(TRIED) && l.contains([':', '：']))
        .collect()
}

/// Whether the line says that it came out as `outcome`.
fn is(line: &str, outcome: &str) -> bool {
    line.split([':', '：']).skip(1).any(|rest| {
        rest.trim_start_matches(|c: char| !c.is_alphanumeric())
            .starts_with(outcome)
    })
}

/// Refuses a pass that tried too little, or found a fault.
fn check(p: &RecordParams) -> Result<(), CaptainError> {
    if p.result != VerdictResult::Pass {
        return Ok(());
    }
    let refused = |why: String, hint: &str| {
        Err(CaptainError::new(ErrorCode::Validation, why)
            .with_hint(format!("nothing was recorded: {hint}")))
    };
    let tried = tried(&p.summary);
    if tried.iter().any(|l| is(l, "fault")) {
        return refused(
            "something went wrong in a way that costs the person, so the task does not pass".into(),
            "record partial, one criterion less than the ones that hold, with a `- [fail] …` line that says what goes wrong and what happens then",
        );
    }
    // "Tried a locked file: the others stay behind" passed as one that held.
    let held = tried.iter().filter(|l| is(l, "held") || is(l, "accepted"));
    let held = held.count();
    if held < LEAST {
        return refused(
            format!(
                "a mistake in this work costs a lot, and the summary names {held} of at least {LEAST} things this check made go wrong and saw held"
            ),
            "try them now, as your brief says (a locked file or a folder without write access, a stop half-way, somebody without permission, the same thing twice), look at what is left, and add a line `Tried <what you made go wrong>: <held | fault>, <what happened>` for each under Details (these words stay English)",
        );
    }
    Ok(())
}

impl Verify {
    /// For its brief; empty for any other check.
    pub(super) fn carefully(&self, task: &Task) -> Result<String, CaptainError> {
        if self.only_took_in(task)? {
            return Ok(String::new());
        }
        Ok(section(task, &self.store.query(|c| marked(c, task))?))
    }

    /// It passed, took in other work since, and is told to look at that alone.
    fn only_took_in(&self, task: &Task) -> Result<bool, CaptainError> {
        let held = self
            .store
            .query(|c| only_merged::still_holds(c, &task.id))?;
        Ok(held.is_some())
    }

    pub(super) fn is_careful(&self, task: &Task) -> Result<bool, CaptainError> {
        Ok(!self.store.query(|c| marked(c, task))?.is_empty())
    }

    /// The model where nobody chose one.
    pub(super) fn own_choice(&self, task: &Task) -> Result<String, CaptainError> {
        let marked = self.store.query(|c| marked(c, task))?;
        Ok(if marked.is_empty() {
            self.model.clone()
        } else {
            careful_model(&self.rt.config, marked.iter().any(|t| t.id != task.id))
        })
    }

    pub(super) fn accounts_for_what_can_go_wrong(
        &self,
        task: &Task,
        run: &Run,
        p: &RecordParams,
    ) -> Result<(), CaptainError> {
        if run.role != RunRole::Verifier || !self.is_careful(task)? || self.only_took_in(task)? {
            return Ok(());
        }
        check(p)
    }
}

#[cfg(test)]
pub(super) const TRIES: &str = "all 1 criteria hold\nDetails:\n- Tried a locked file: held, the others moved\n- Tried a full disk: held, nothing moved\n- Tried a stop half-way: held, it went on";

#[cfg(test)]
#[path = "careful_tests.rs"]
mod tests;
