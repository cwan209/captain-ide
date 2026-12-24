//! `claude -p` without tools (checked on 2.1.357, 82 calls, 12/24).

use serde::Deserialize;

use super::launch::host_env;
use crate::types::{Answer, Question, QuestionPlan};

pub fn plan(q: &Question) -> QuestionPlan {
    let mut env = host_env(&q.host_env);
    env.insert("ENABLE_CLAUDEAI_MCP_SERVERS".into(), "false".into());
    let cap = q.max_cost_usd.to_string();
    // Not the person's own settings: their hooks and plugins would run for a question they never
    // see. The prompt goes in by stdin, as it is longer than some systems allow an argument to be.
    let args = [
        "-p",
        "--model",
        &q.model,
        "--tools",
        "",
        "--system-prompt",
        &q.system,
        "--setting-sources",
        "project,local",
        "--strict-mcp-config",
        "--no-session-persistence",
        "--max-budget-usd",
        &cap,
        "--output-format",
        "json",
    ];
    QuestionPlan {
        file: q.agent_path.clone().unwrap_or_else(|| "claude".into()),
        args: args.map(str::to_owned).to_vec(),
        env,
        stdin: q.prompt.clone(),
    }
}

#[derive(Deserialize)]
struct Printed {
    #[serde(default)]
    is_error: bool,
    result: Option<String>,
    subtype: Option<String>,
    total_cost_usd: Option<f64>,
}

/// What it printed. `Err`: why there is no answer, in Claude's words.
pub fn answer(stdout: &str) -> Result<Answer, String> {
    let p: Printed =
        serde_json::from_str(stdout.trim()).map_err(|_| "it printed no result".to_owned())?;
    match p.result {
        Some(text) if !p.is_error => Ok(Answer {
            text,
            cost_usd: p.total_cost_usd,
        }),
        why => Err(why
            .or(p.subtype)
            .unwrap_or_else(|| "it printed no result".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_is_not_an_answer() {
        let ok = r#"{"type":"result","subtype":"success","is_error":false,"result":"hi","total_cost_usd":0.03}"#;
        let a = answer(ok).unwrap();
        assert_eq!((a.text.as_str(), a.cost_usd), ("hi", Some(0.03)));
        let limit = r#"{"type":"result","subtype":"success","is_error":true,"result":"You've hit your limit"}"#;
        assert_eq!(answer(limit).unwrap_err(), "You've hit your limit");
        let budget = r#"{"type":"result","subtype":"error_max_budget_usd","is_error":true}"#;
        assert_eq!(answer(budget).unwrap_err(), "error_max_budget_usd");
        assert!(answer("Segmentation fault").is_err());
    }

    #[test]
    fn it_gets_no_tools_and_only_the_environment_claude_needs() {
        let host = [("HOME", "/h"), ("CLAUDE_CONFIG_DIR", "/c"), ("SECRET", "s")];
        let q = Question {
            system: "s".into(),
            prompt: "p".into(),
            model: "sonnet".into(),
            max_cost_usd: 0.5,
            host_env: host.map(|(k, v)| (k.to_owned(), v.to_owned())).into(),
            agent_path: None,
        };
        let p = plan(&q);
        let tools = p.args.iter().position(|a| a == "--tools").unwrap();
        assert_eq!(p.args[tools + 1], "");
        assert_eq!(p.env.get("CLAUDE_CONFIG_DIR").unwrap(), "/c");
        assert!(!p.env.contains_key("SECRET"));
        assert_eq!((p.file.as_str(), p.stdin.as_str()), ("claude", "p"));
    }
}
