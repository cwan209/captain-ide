/// A tool call of a headless run as its stream shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolTalk {
    /// `what`: the tool and what it was given ("Bash: make test").
    Starts { id: String, what: String },
    /// `result`: all it gave back.
    Ends { id: String, result: String },
}
