use std::path::PathBuf;

/// A command that checks the code (tests, a linter, a build) as an agent starts or ends it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckCall {
    /// Tells the calls of one run apart.
    pub key: String,
    /// Of a line that also edits files, only the checks.
    pub command: String,
    /// The directory it runs in and every path it names. It is about the task's files only if all
    /// of them are.
    pub places: Vec<PathBuf>,
    /// The checks alone, as a line whose exit code is theirs: what the daemon can run itself where the
    /// agent's own line hid how they ended. `None`: they cannot be told apart from the rest.
    pub again: Option<String>,
    /// Where the line starts.
    pub dir: PathBuf,
    /// There are tests among them, not only a linter or a build, and as far as it shows some ran.
    pub tests: bool,
    /// The same line changed files before the check, which so ran on the files it leaves.
    pub edits: bool,
    /// `None`: it starts.
    pub end: Option<CheckEnd>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckEnd {
    pub ok: bool,
    /// Whether `ok` is about the check itself: a pipe or a `;` hides its exit code.
    pub sure: bool,
    /// What it printed.
    pub output: String,
}
