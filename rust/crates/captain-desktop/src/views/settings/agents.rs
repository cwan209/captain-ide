//! Claude, Codex or Gemini for each role (`agents.list`, `agents.choose`): what the daemon answers, and
//! what the page says about it.

use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;
use serde_json::Value;

use crate::{t, tf};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Program {
    pub program: String,
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RoleAgent {
    pub role: String,
    pub chosen: Option<String>,
    pub model: String,
    pub program: String,
    pub able: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Agents {
    pub programs: Vec<Program>,
    pub roles: Vec<RoleAgent>,
}

/// What each program is called, and the models offered for it beside its own default.
pub const PROGRAMS: [(&str, &str, &[&str]); 3] = [
    ("claude", "Claude", &["opus", "sonnet", "haiku"]),
    (
        "codex",
        "Codex",
        &["gpt-6.3-astra", "gpt-6.2-sol", "gpt-6.1-terra"],
    ),
    (
        "gemini",
        "Gemini",
        // What a Google AI plan has. agy takes its default, and says nothing, for one it lacks.
        &["gemini-helium", "gemini-4-hydrogen"],
    ),
];

/// # Errors
/// The daemon refused, or its answer is not one this app knows.
pub fn parse(v: Value) -> Result<Agents, CaptainError> {
    serde_json::from_value(v).map_err(|e| {
        let said = tf!(
            "agents.list 的结果读不懂：{e}",
            "Cannot read the agents.list result: {e}"
        );
        CaptainError::new(ErrorCode::Validation, said)
    })
}

impl RoleAgent {
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self.role.as_str() {
            "leader" => t!("计划和带队", "Planning and leading"),
            "worker" => t!("干活", "Doing the work"),
            _ => t!("验收", "Checking the result"),
        }
    }

    #[must_use]
    pub fn can_use(&self, program: &str) -> bool {
        self.able.iter().any(|p| p == program)
    }

    /// The models to pick from for the program the person chose; a name of their own is kept.
    #[must_use]
    pub fn models(&self) -> Vec<String> {
        let Some(chosen) = &self.chosen else {
            return Vec::new();
        };
        let Some((id, _, known)) = PROGRAMS.iter().find(|(id, ..)| *id == self.program) else {
            return Vec::new();
        };
        let mut all = vec![(*id).to_owned()];
        all.extend(known.iter().map(|m| (*m).to_owned()));
        if !all.contains(chosen) {
            all.push(chosen.clone());
        }
        all
    }

    /// What runs now, and why.
    #[must_use]
    pub fn now(&self) -> String {
        let own = PROGRAMS.iter().any(|(id, ..)| *id == self.model);
        let name = PROGRAMS
            .iter()
            .find(|(id, ..)| *id == self.program)
            .map_or(self.program.as_str(), |(_, name, _)| name);
        let runs = if own {
            tf!("{name}（它的默认模型）", "{name} (its default model)")
        } else {
            format!("{name} {}", self.model)
        };
        if self.chosen.is_none() {
            tf!("自动：现在用 {runs}", "Automatic: {runs} for now")
        } else {
            tf!("用 {runs}", "Runs on {runs}")
        }
    }
}

/// `opus`, or that the program decides.
#[must_use]
pub fn model_label(model: &str) -> String {
    if PROGRAMS.iter().any(|(id, ..)| *id == model) {
        t!("默认模型", "Its default").to_owned()
    } else {
        model.to_owned()
    }
}

impl Agents {
    fn state(&self, program: &str) -> &str {
        let found = self.programs.iter().find(|p| p.program == program);
        found.map_or("unknown", |p| p.state.as_str())
    }

    fn ready(&self, program: &str) -> bool {
        !matches!(self.state(program), "missing" | "signed_out")
    }

    /// `Claude：已登录`, for each program, and whether it is ready.
    #[must_use]
    pub fn programs(&self) -> Vec<(String, bool)> {
        let said = |(id, name, _): &(&str, &str, &[&str])| {
            let state = match self.state(id) {
                "signed_in" => t!("已登录", "signed in"),
                "signed_out" => t!("没登录", "not signed in"),
                "missing" => t!("没装", "not installed"),
                _ => t!("状态不明", "state unknown"),
            };
            (tf!("{name}：{state}", "{name}: {state}"), self.ready(id))
        };
        PROGRAMS.iter().map(said).collect()
    }

    /// What does not work as things stand, one line each.
    #[must_use]
    pub fn missing(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (id, name, _) in PROGRAMS {
            if self.ready(id) {
                continue;
            }
            let mut stuck: Vec<&str> = self
                .roles
                .iter()
                .filter(|r| r.program == id)
                .map(RoleAgent::label)
                .collect();
            if id == "claude" {
                stuck.push(t!("聊天", "The chat"));
            }
            if stuck.is_empty() {
                continue;
            }
            let stuck = stuck.join(t!("、", ", "));
            let how = if id == "gemini" && self.state(id) == "missing" {
                t!(
                    "先装好 Google 的 Antigravity CLI（agy）再登录",
                    "Install Google's Antigravity CLI (agy) and sign in"
                )
            } else if self.state(id) == "missing" {
                t!("先装好它再登录", "Install it and sign in")
            } else if id == "claude" {
                t!(
                    "在终端运行 claude auth login",
                    "Run claude auth login in a terminal"
                )
            } else if id == "gemini" {
                t!("在终端运行 agy login", "Run agy login in a terminal")
            } else {
                t!("在终端运行 codex login", "Run codex login in a terminal")
            };
            out.push(tf!(
                "{name} 现在用不了，这些做不了：{stuck}。{how}。",
                "{name} is not ready, so these do not work: {stuck}. {how}."
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn role(role: &str, chosen: Option<&str>, model: &str, program: &str) -> Value {
        let able = if role == "worker" {
            json!(["claude", "codex"])
        } else {
            json!(["claude"])
        };
        json!({"role": role, "chosen": chosen, "model": model, "program": program, "able": able})
    }

    fn agents(claude: &str, codex: &str, worker: &Value) -> Agents {
        parse(json!({
            "programs": [{"program": "claude", "state": claude}, {"program": "codex", "state": codex}],
            "roles": [role("leader", None, "opus", "claude"), worker, role("verifier", None, "haiku", "claude")],
        }))
        .unwrap()
    }

    #[test]
    fn a_computer_with_codex_alone_says_what_does_not_work() {
        let a = agents(
            "signed_out",
            "signed_in",
            &role("worker", None, "codex", "codex"),
        );
        assert_eq!(
            a.missing(),
            [
                "Claude 现在用不了，这些做不了：计划和带队、验收、聊天。在终端运行 claude auth login。"
            ]
        );
        assert_eq!(a.roles[1].now(), "自动：现在用 Codex（它的默认模型）");
        assert_eq!(a.programs()[0], ("Claude：没登录".to_owned(), false));
        let all = agents(
            "signed_in",
            "missing",
            &role("worker", None, "opus", "claude"),
        );
        assert!(all.missing().is_empty());
        assert_eq!(all.programs()[2].0, "Gemini：状态不明", "an older daemon");
        assert_eq!(all.roles[0].now(), "自动：现在用 Claude opus");
    }

    #[test]
    fn gemini_is_named_by_the_program_to_install() {
        let worker = role("worker", Some("gemini"), "gemini", "gemini");
        let mut a = agents("signed_in", "missing", &worker);
        assert_eq!(a.roles[1].now(), "用 Gemini（它的默认模型）");
        assert!(a.missing().is_empty());
        for (state, how) in [
            ("missing", "先装好 Google 的 Antigravity CLI（agy）再登录"),
            ("signed_out", "在终端运行 agy login"),
        ] {
            a.programs.push(Program {
                program: "gemini".to_owned(),
                state: state.to_owned(),
            });
            let said = format!("Gemini 现在用不了，这些做不了：干活。{how}。");
            assert_eq!(a.missing(), [said]);
            a.programs.pop();
        }
    }

    #[test]
    fn a_model_of_the_persons_own_stays_among_the_choices() {
        let a = agents(
            "signed_in",
            "signed_in",
            &role("worker", Some("gpt-9"), "gpt-9", "codex"),
        );
        let worker = &a.roles[1];
        assert_eq!(worker.models().first().unwrap(), "codex");
        assert_eq!(worker.models().last().unwrap(), "gpt-9");
        assert_eq!(worker.now(), "用 Codex gpt-9");
        assert!(a.roles[0].models().is_empty() && !a.roles[0].can_use("codex"));
        assert_eq!(model_label("codex"), "默认模型");
    }
}
