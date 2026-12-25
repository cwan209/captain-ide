//! Counted facts, each with an id that a finding can point at, so that no number in a finding is
//! the model's own.

use std::fmt::Write as _;

use super::shown::Shown;

/// Declared in the order of what matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FactKind {
    /// The person was called back to a task whose plan they had approved.
    CalledBack,
    /// How many workers were at a task at once.
    Pace,
    /// Work on a subtask that had already been checked.
    Again,
    /// The same kind of command in several runs.
    Repeated,
    /// Agents woken to say that there is nothing to do.
    Woken,
    /// A check that did not pass.
    CheckFailed,
    /// What one role on one model cost.
    Spent,
}

impl FactKind {
    const ALL: [Self; 7] = [
        Self::CalledBack,
        Self::Pace,
        Self::Again,
        Self::Repeated,
        Self::Woken,
        Self::CheckFailed,
        Self::Spent,
    ];

    const fn letter(self) -> char {
        match self {
            Self::CalledBack => 'C',
            Self::Pace => 'P',
            Self::Again => 'A',
            Self::Repeated => 'R',
            Self::Woken => 'W',
            Self::CheckFailed => 'F',
            Self::Spent => 'S',
        }
    }

    const fn heading(self) -> &'static str {
        match self {
            Self::CalledBack => {
                "Called back: each time the person was called back after they had approved the plan"
            }
            Self::Pace => {
                "Pace: how many workers were at a task at once after its plan was approved"
            }
            Self::Again => "Again: work on a subtask between two of its checks",
            Self::Repeated => "Repeated: the same kind of command in several runs",
            Self::Woken => "Woken: turns of an agent that was woken and did nothing",
            Self::CheckFailed => "Failed checks",
            Self::Spent => "Spent: roles and models",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Cost {
    /// Times the person was called back.
    pub calls: u64,
    pub ms: u64,
    pub usd: f64,
}

impl Cost {
    pub fn add(&mut self, o: &Self) {
        self.calls += o.calls;
        self.ms += o.ms;
        self.usd += o.usd;
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fact {
    pub kind: FactKind,
    pub cost: Cost,
    /// One line, then what shows it, for the model. Holds words of agents and of the person: data
    /// only.
    pub text: String,
    /// For the person, as evidence.
    pub shown: Shown,
    /// The task it was seen in, when it is one.
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Facts {
    /// Top-level tasks looked at: id and title, newest first.
    pub tasks: Vec<(String, String)>,
    pub usd: f64,
    /// Every call back, and those that closed before the person did anything.
    pub called_back: u64,
    pub closed_by_themselves: u64,
    /// Sorted by kind.
    pub facts: Vec<Fact>,
}

impl Facts {
    /// `C1`, `C2`, `R1`…, in the order of `facts`.
    #[must_use]
    pub fn with_ids(&self) -> Vec<(String, &Fact)> {
        FactKind::ALL
            .iter()
            .flat_map(|k| {
                self.facts
                    .iter()
                    .filter(move |f| f.kind == *k)
                    .enumerate()
                    .map(move |(i, f)| (format!("{}{}", k.letter(), i + 1), f))
            })
            .collect()
    }

    /// As the model reads them.
    #[must_use]
    pub fn text(&self) -> String {
        let mut out = format!(
            "{} tasks, ${:.2} in all. The person was called back {} times, {} of them for something that closed before they did anything.\n",
            self.tasks.len(),
            self.usd,
            self.called_back,
            self.closed_by_themselves
        );
        let mut last = None;
        for (id, f) in self.with_ids() {
            if last != Some(f.kind) {
                let _ = write!(out, "\n## {}\n", f.kind.heading());
                last = Some(f.kind);
            }
            let _ = writeln!(out, "{id}. {}", f.text);
        }
        out
    }
}
