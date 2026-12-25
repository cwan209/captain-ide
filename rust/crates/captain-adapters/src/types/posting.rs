//! What an agent's command would write on GitHub.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Posting {
    /// One comment or answer, all of it known.
    One(Post),
    /// It writes there, but not everything it writes can be read from the command.
    Unclear,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Post {
    /// `owner/name`; `None`: that of the folder the command runs in.
    pub repo: Option<String>,
    pub number: u64,
    /// The number is an issue's, as far as the command says.
    pub issue: bool,
    /// The comment on the code that it answers.
    pub answers: Option<u64>,
    pub text: String,
}
