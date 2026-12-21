//! Sending the form: the daemon calls in order, each one decided by the last answer. The page
//! runs a call through the store and hands the answer back; nothing here waits or does IO, so the
//! whole sequence is tested without a daemon.

use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::form::{Field, NewTask, RepoChoice};
use crate::views::{Call, failed};
use crate::{t, tf};

/// What happens next.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Call(Call),
    /// The task is there (and approved for 直接跑): open its page.
    Done {
        id: String,
    },
    /// Stopped. `task` is set when the draft exists but was not approved: its page still opens,
    /// where the plan tab says what is missing.
    Failed {
        field: Option<Field>,
        message: String,
        task: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Repo,
    Create,
    Get,
    Approve,
    Over,
}

#[derive(Debug)]
pub struct Flow {
    task: NewTask,
    stage: Stage,
    id: Option<String>,
    /// What already happened that cancelling does not undo, for the page to show.
    pub notes: Vec<String>,
    /// A repository made on the way: a second try must pick it, not make it again.
    pub repo_made: Option<String>,
}

impl Flow {
    /// The flow and its first call.
    #[must_use]
    pub fn start(task: NewTask) -> (Self, Step) {
        let (stage, first) = match &task.repo {
            RepoChoice::New { name, github } => {
                let mut p = json!({"name": name});
                if *github {
                    p["github"] = json!(true);
                }
                (Stage::Repo, Call::new("repo.create", p))
            }
            _ => (
                Stage::Create,
                Call::new("task.create", task.create_params()),
            ),
        };
        let flow = Self {
            task,
            stage,
            id: None,
            notes: Vec::new(),
            repo_made: None,
        };
        (flow, Step::Call(first))
    }

    /// The answer to the last call.
    pub fn answer(&mut self, result: Result<Value, CaptainError>) -> Step {
        let stage = self.stage;
        self.stage = Stage::Over;
        let v = match result {
            Ok(v) => v,
            Err(e) => return self.failed(stage, &e),
        };
        match stage {
            Stage::Repo => {
                self.repo_made(&v);
                self.stage = Stage::Create;
                Step::Call(Call::new("task.create", self.task.create_params()))
            }
            Stage::Create => {
                let id = str_at(&v, "/task/id");
                if !self.task.run {
                    return Step::Done { id };
                }
                self.id = Some(id.clone());
                self.stage = Stage::Get;
                Step::Call(Call::new("task.get", json!({"id": id})))
            }
            Stage::Get => {
                let id = self.id.clone().unwrap_or_default();
                let version = v.pointer("/task/version").cloned().unwrap_or(Value::Null);
                self.stage = Stage::Approve;
                Step::Call(Call::new(
                    "plan.approve",
                    json!({"id": id, "expectVersion": version}),
                ))
            }
            Stage::Approve => Step::Done {
                id: self.id.clone().unwrap_or_default(),
            },
            Stage::Over => Step::Failed {
                field: None,
                message: t!("已经结束了", "Already ended").to_owned(),
                task: self.id.clone(),
            },
        }
    }

    fn repo_made(&mut self, v: &Value) {
        let name = match &self.task.repo {
            RepoChoice::New { name, .. } => name.clone(),
            _ => return,
        };
        self.notes.push(tf!(
            "已新建仓库 {name}（取消这个任务，仓库也会留着）",
            "Created repo {name} (it stays even if you cancel this task)"
        ));
        match v.pointer("/remote/state").and_then(Value::as_str) {
            Some("asked") => self.notes.push(
                t!(
                    "GitHub 远程要你在“等你处理”里同意后才建",
                    "The GitHub remote is created after you agree under “Needs you”"
                )
                .to_owned(),
            ),
            Some("failed") => self.notes.push(tf!(
                "GitHub 远程没建成：{}（仓库本地可以用）",
                "The GitHub remote was not created: {} (the repo works locally)",
                str_at(v, "/remote/error")
            )),
            _ => {}
        }
        self.repo_made = Some(name);
    }

    fn failed(&self, stage: Stage, e: &CaptainError) -> Step {
        let (field, message) = match stage {
            Stage::Repo if e.code() == ErrorCode::Conflict => {
                let name = match &self.task.repo {
                    RepoChoice::New { name, .. } => name.as_str(),
                    _ => "",
                };
                (
                    Some(Field::Repo),
                    tf!(
                        "已经有 {name} 了：是仓库的话直接选它，否则换个名字",
                        "{name} already exists: if it is a repo, pick it; otherwise choose another name"
                    ),
                )
            }
            Stage::Repo => (Some(Field::Repo), failed(t!("新建仓库", "New repo"), e)),
            Stage::Create => (None, failed(t!("新建", "Create"), e)),
            Stage::Get | Stage::Approve | Stage::Over => (
                None,
                tf!(
                    "{}（草稿已建好，在计划页批准）",
                    "{} (draft created, approve it on the plan page)",
                    failed(t!("批准", "Approve"), e)
                ),
            ),
        };
        Step::Failed {
            field,
            message,
            task: self.id.clone(),
        }
    }
}

fn str_at(v: &Value, ptr: &str) -> String {
    v.pointer(ptr)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}
