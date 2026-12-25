//! Which agent program runs a model. A model's name says it, so nobody has to choose both.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::types::{Adapter, AgentRole};
use crate::{ClaudeCode, Codex, Gemini, codex, gemini};

/// Every agent Quoll can start, by id.
#[must_use]
pub fn all() -> BTreeMap<String, Arc<dyn Adapter>> {
    let agents: [Arc<dyn Adapter>; 3] = [
        Arc::new(ClaudeCode::new()),
        Arc::new(Codex::new()),
        Arc::new(Gemini::new()),
    ];
    agents.into_iter().map(|a| (a.id().to_owned(), a)).collect()
}

/// The id of the agent that runs `model`.
#[must_use]
pub fn agent_of(model: &str) -> &'static str {
    if codex::is_codex_model(model) {
        "codex"
    } else if gemini::is_gemini_model(model) {
        "gemini"
    } else {
        "claude-code"
    }
}

/// What a person calls the agent with this id.
#[must_use]
pub fn called(agent: &str) -> &'static str {
    match agent {
        "codex" => "Codex",
        "gemini" => "Gemini",
        _ => "Claude",
    }
}

/// Whether the agent of `model` can do `role` at all.
#[must_use]
pub fn can_be(model: &str, role: AgentRole) -> bool {
    match agent_of(model) {
        "codex" => role != AgentRole::Captain,
        "gemini" => role == AgentRole::Worker,
        _ => true,
    }
}

/// Whether the agent of `model` can run without a terminal. One that cannot also keeps no budget of
/// its own and sends no bill at the end of a turn.
#[must_use]
pub fn runs_headless(model: &str) -> bool {
    agent_of(model) == "claude-code"
}

/// The variable that names an agent's program, when it is not the one on the `PATH`.
#[must_use]
pub fn path_variable(agent: &str) -> &'static str {
    match agent {
        "codex" => "CAPTAIN_CODEX_PATH",
        "gemini" => "CAPTAIN_GEMINI_PATH",
        _ => "CAPTAIN_CLAUDE_PATH",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_models_name_picks_its_agent() {
        for (model, agent) in [
            ("opus", "claude-code"),
            ("claude-opus-5-6", "claude-code"),
            ("GPT-6.2-sol", "codex"),
            ("codex", "codex"),
            ("gemini", "gemini"),
            ("gemini-4-neon", "gemini"),
        ] {
            assert_eq!(agent_of(model), agent);
            assert!(all().contains_key(agent));
        }
        assert!(can_be("codex", AgentRole::Verifier) && can_be("codex", AgentRole::Leader));
        assert!(can_be("codex", AgentRole::Worker) && !can_be("codex", AgentRole::Captain));
        assert!(can_be("opus", AgentRole::Leader));
        assert!(can_be("gemini", AgentRole::Worker) && !can_be("gemini", AgentRole::Verifier));
        for (model, agent) in [
            ("opus", "claude-code"),
            ("codex", "codex"),
            ("gemini", "gemini"),
        ] {
            assert_eq!(runs_headless(model), all()[agent].capabilities().headless);
        }
    }
}
