//! `agents.list` and `agents.choose`: Claude, Codex or Gemini for each role, for the app's settings page and
//! the command line. The choice stands in `config.json`, where the person can also write it.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use captain_adapters::pick::{agent_of, called, can_be};
use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::programs::{Found, Programs};
use super::system::Empty;
use super::tasks::input::check_model;
use super::tasks::role_models::{ANY_CLAUDE, ANY_CODEX, ANY_GEMINI, ROLES, chosen, usual, written};
use crate::domain::{Call, Domain, Registry};
use crate::files::write_private;
use crate::runtime::Runtime;

/// The word that leaves a role to Quoll.
const AUTO: &str = "auto";

#[derive(Debug, Default)]
pub struct Agents {
    /// One writer at a time: each reads the file, changes one name and writes it whole.
    writing: Mutex<()>,
}

#[derive(Debug, Deserialize)]
struct Choose {
    role: String,
    model: String,
}

#[derive(Debug, Serialize)]
struct ProgramState {
    program: &'static str,
    state: &'static str,
}

#[derive(Debug, Serialize)]
struct RoleAgent {
    role: &'static str,
    chosen: Option<String>,
    model: String,
    program: &'static str,
    able: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
struct Listed {
    programs: [ProgramState; 3],
    roles: Vec<RoleAgent>,
}

const fn state(found: Found) -> &'static str {
    match found {
        Found::SignedIn => "signed_in",
        Found::SignedOut => "signed_out",
        Found::Missing => "missing",
        Found::Unknown => "unknown",
    }
}

fn program(model: &str) -> &'static str {
    [ANY_CODEX, ANY_GEMINI]
        .into_iter()
        .find(|any| agent_of(any) == agent_of(model))
        .unwrap_or(ANY_CLAUDE)
}

fn listed(rt: &Runtime, found: Programs) -> Listed {
    let mut said = written(&rt.config.home);
    let of = |program, found| ProgramState {
        program,
        state: state(found),
    };
    Listed {
        programs: [
            of(ANY_CLAUDE, found.claude),
            of(ANY_CODEX, found.codex),
            of(ANY_GEMINI, found.gemini),
        ],
        roles: ROLES
            .iter()
            .map(|(name, role, able)| {
                let model =
                    chosen(&rt.config, found, *role).unwrap_or_else(|| usual(&rt.config, *role));
                RoleAgent {
                    role: name,
                    chosen: said.remove(name),
                    program: program(&model),
                    model,
                    able: [ANY_CLAUDE, ANY_CODEX, ANY_GEMINI]
                        .into_iter()
                        .filter(|p| can_be(p, *able))
                        .collect(),
                }
            })
            .collect(),
    }
}

/// `raw` (`config.json`) with `role` set to `model`; `None` takes the choice out. Everything else
/// stays, in its order.
fn with_choice(raw: &str, role: &str, model: Option<&str>) -> Result<String, CaptainError> {
    let broken = |what: String| {
        CaptainError::new(ErrorCode::Conflict, format!("config.json {what}"))
            .with_hint("mend ~/.captain/config.json first; `capi doctor` says what is wrong")
    };
    let mut all: Map<String, Value> = if raw.trim().is_empty() {
        Map::new()
    } else {
        serde_json::from_str(raw).map_err(|e| broken(format!("cannot be read: {e}")))?
    };
    let agents = all.entry("agents").or_insert_with(|| json!({}));
    let Some(agents) = agents.as_object_mut() else {
        return Err(broken("has an \"agents\" that is no {…}".to_owned()));
    };
    let models = agents.entry("models").or_insert_with(|| json!({}));
    if !models.is_object() {
        *models = json!({});
    }
    if let Some(models) = models.as_object_mut() {
        match model {
            Some(m) => _ = models.insert(role.to_owned(), json!(m)),
            None => _ = models.shift_remove(role),
        }
    }
    serde_json::to_string_pretty(&all)
        .map(|s| s + "\n")
        .map_err(|e| broken(e.to_string()))
}

fn save(home: &Path, role: &str, model: Option<&str>) -> Result<(), CaptainError> {
    let path = home.join("config.json");
    // Kept in a dotfiles repository by some: the link stays, the file behind it changes.
    let path = path.canonicalize().unwrap_or(path);
    let internal = |e: std::io::Error| {
        CaptainError::new(ErrorCode::Internal, format!("{}: {e}", path.display()))
    };
    let raw = match std::fs::read_to_string(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        read => read.map_err(internal)?,
    };
    write_private(&path, with_choice(&raw, role, model)?.as_bytes()).map_err(internal)
}

impl Agents {
    fn choose(&self, rt: &Runtime, p: &Choose) -> Result<(), CaptainError> {
        let model = (p.model != AUTO).then_some(p.model.as_str());
        if let Some(m) = model {
            check_model(m)?;
            let able = ROLES.iter().any(|(n, _, r)| *n == p.role && can_be(m, *r));
            if !able {
                let agent = called(agent_of(m));
                return Err(CaptainError::new(
                    ErrorCode::Validation,
                    format!("{agent} cannot be a {} yet", p.role),
                )
                .with_hint("`capi agents list` says what each role can run on"));
            }
        }
        let _one = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        save(&rt.config.home, &p.role, model)
    }
}

impl Domain for Agents {
    fn name(&self) -> &'static str {
        "agents"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        reg.method("agents.list", |_: Empty, call: Call| async move {
            let found = call.rt.programs.fresh(&call.rt.config).await;
            Ok(listed(&call.rt, found))
        })?;
        reg.method("agents.choose", move |p: Choose, call: Call| {
            let me = Arc::clone(&self);
            async move {
                me.choose(&call.rt, &p)?;
                let found = call.rt.programs.known(&call.rt.config).await;
                Ok(listed(&call.rt, found))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::Harness;

    #[test]
    fn a_choice_changes_one_name_and_keeps_the_rest_in_order() {
        let raw = r#"{"git":{"integration":"tree"},"agents":{"userMcp":false},"editor":"zed"}"#;
        let one = with_choice(raw, "worker", Some("codex")).unwrap();
        let line = |s: &str| serde_json::from_str::<Value>(s).unwrap().to_string();
        assert_eq!(
            line(&one),
            r#"{"git":{"integration":"tree"},"agents":{"userMcp":false,"models":{"worker":"codex"}},"editor":"zed"}"#
        );
        let none = with_choice(&one, "worker", None).unwrap();
        assert!(line(&none).contains(r#""models":{}"#));
        assert!(with_choice("", "leader", Some("opus")).is_ok());
        assert!(with_choice(r#"{"agents":{},}"#, "worker", None).is_err());
        assert!(with_choice(r#"{"agents":5}"#, "worker", None).is_err());
    }

    #[tokio::test]
    async fn the_person_chooses_and_sees_what_each_role_runs_on() {
        let h = Harness::new(true).await;
        std::fs::create_dir_all(&h.rt.config.home).unwrap();
        let before = h.ok("agents.list", json!({})).await;
        assert_eq!(before["programs"][0]["state"], "unknown");
        let worker = |v: &Value| v["roles"][1].clone();
        assert_eq!(worker(&before)["role"], "worker");
        assert_eq!(worker(&before)["chosen"], Value::Null);
        assert_eq!(worker(&before)["program"], "claude");
        assert_eq!(
            worker(&before)["able"],
            json!(["claude", "codex", "gemini"])
        );

        let p = json!({"role": "worker", "model": "gpt-6.2-sol"});
        let after = h.ok("agents.choose", p).await;
        assert_eq!(worker(&after)["chosen"], "gpt-6.2-sol");
        assert_eq!(worker(&after)["program"], "codex");
        let p = json!({"role": "worker", "model": "gemini"});
        assert_eq!(worker(&h.ok("agents.choose", p).await)["program"], "gemini");
        let p = json!({"role": "leader", "model": "gemini"});
        let no = h.user("agents.choose", p).await.unwrap_err();
        assert!(no.message.contains("Gemini cannot be a leader yet"));
        let p = json!({"role": "worker", "model": "auto"});
        assert_eq!(h.ok("agents.choose", p).await, before);
    }

    #[tokio::test]
    async fn what_is_no_model_changes_nothing() {
        let h = Harness::new(true).await;
        let p = json!({"role": "leader", "model": "two words"});
        h.user("agents.choose", p).await.unwrap_err();
        assert!(!h.rt.config.home.join("config.json").exists());
    }
}
