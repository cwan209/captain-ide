/// What one tool call shows of the work an agent does, as far as the tool itself tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStep {
    /// Changed a file that is not prose.
    Edit,
    TestsStart,
    TestsPass,
    TestsFail,
    /// Read or searched.
    Read,
    Other,
}
