//! A question to the model alone: no tools, no session, nobody to talk back. For the daemon's own
//! small jobs, which are not a run.

use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub system: String,
    pub prompt: String,
    pub model: String,
    pub max_cost_usd: f64,
    /// The daemon's environment; only an allow-list is copied.
    pub host_env: BTreeMap<String, String>,
    pub agent_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionPlan {
    pub file: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub stdin: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub text: String,
    pub cost_usd: Option<f64>,
}

/// Why there is no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoAnswer {
    /// In the agent's words.
    pub why: String,
    /// It has nothing to do with the question, and the same one may be answered later: a usage
    /// limit, no sign-in, an outage.
    pub passes: bool,
}
