//! One question to a model, without tools, for what the daemon does with lessons by itself.

use std::time::Duration;

use captain_adapters::{Answer, NoAnswer, Question};

use super::super::proc::{self, Spec};
use super::super::runs::default_adapters;
use super::super::text::clip;
use crate::runtime::Runtime;

pub(super) struct Asked<'a> {
    pub system: &'a str,
    pub prompt: String,
    pub model: &'a str,
    pub max_cost_usd: f64,
    pub within: Duration,
}

pub(super) async fn ask(rt: &Runtime, asked: Asked<'_>) -> Result<Answer, NoAnswer> {
    let cfg = &rt.config;
    let q = Question {
        system: asked.system.into(),
        prompt: asked.prompt,
        model: asked.model.into(),
        max_cost_usd: asked.max_cost_usd,
        host_env: cfg.vars().clone(),
        agent_path: cfg.var("CAPTAIN_CLAUDE_PATH").map(str::to_owned),
    };
    let (agent, plan) = default_adapters()
        .into_values()
        .find_map(|a| {
            let plan = a.question_plan(&q)?;
            Some((a, plan))
        })
        .ok_or_else(|| NoAnswer {
            why: "no agent here answers a single question".into(),
            passes: true,
        })?;
    let out = proc::run(Spec {
        program: &plan.file,
        args: plan.args,
        cwd: Some(&cfg.home),
        env: plan.env,
        stdin: Some(&plan.stdin),
        timeout: asked.within,
        ..Spec::default()
    })
    .await;
    agent.answer(&out.stdout).map_err(|mut no| {
        let said = clip(&out.stderr, 300);
        if !said.is_empty() {
            no.why = format!("{}: {said}", no.why);
        }
        no.passes |= out.code == proc::NOT_STARTED
            || (out.stdout.trim().is_empty() && machine_fault(&out.stderr));
        no
    })
}

/// The agent ended at a file or folder the system refused it, before it asked anything. That says
/// nothing about the question: counted against a task, a closed temporary folder made its lessons
/// be passed over for good (12/24).
fn machine_fault(stderr: &str) -> bool {
    const REFUSED: [&str; 10] = [
        "EACCES", "EEXIST", "EIO", "EMFILE", "ENFILE", "ENOENT", "ENOMEM", "ENOSPC", "EPERM",
        "EROFS",
    ];
    stderr
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| REFUSED.contains(&word))
}

/// The JSON object in a model's answer, whatever it wrote around it.
pub(super) fn json(answer: &str) -> &str {
    answer
        .find('{')
        .zip(answer.rfind('}'))
        .and_then(|(from, to)| answer.get(from..=to))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::machine_fault;

    #[test]
    fn a_refusal_of_the_system_is_told_from_a_crash() {
        assert!(machine_fault(
            "Error: EEXIST: file already exists, mkdir '/tmp/x'"
        ));
        assert!(machine_fault("ENOSPC: no space left on device, write"));
        assert!(!machine_fault("Segmentation fault"));
        assert!(!machine_fault(""));
    }
}
