//! Where screenshots go, and recording one as evidence on a task.

use std::path::{Path, PathBuf};

use captain_core::domains::tasks::LogParams;
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::{Browser, EvidenceParams, err, is_agent};
use crate::domain::Call;

impl Browser {
    pub(super) fn shot_path(
        &self,
        call: &Call,
        tab: &str,
        out: Option<&str>,
    ) -> Result<PathBuf, CaptainError> {
        let stamp = self.rt.clock.now_iso().replace([':', '.'], "-");
        let Some(out) = out else {
            // Not the run directory: agents may not read `<home>/runs` (sandbox), and they must be
            // able to look at what they shot.
            let who = call.caller.run.as_ref().map_or("user", |r| r.id.as_str());
            let dir = self.opts.artifacts_dir.join("shots").join(who);
            return Ok(dir.join(format!("{tab}-{stamp}.png")));
        };
        let path = PathBuf::from(out);
        if !path.is_absolute() {
            return Err(err(ErrorCode::Validation, "--out must be an absolute path"));
        }
        if path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(err(ErrorCode::Validation, "--out may not contain .."));
        }
        if path.extension().and_then(|e| e.to_str()) != Some("png") {
            return Err(err(ErrorCode::Validation, "--out must end in .png"));
        }
        if is_agent(call) {
            // The daemon writes the file, so an agent names only places it could write itself.
            let ok = path.starts_with(&self.opts.worktrees_dir);
            if !ok {
                return Err(err(
                    ErrorCode::Forbidden,
                    "agents save screenshots in their worktree (or leave out --out)",
                )
                .with_hint("leave out --out to save under the Captain home's artifacts"));
            }
        }
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(err(ErrorCode::Forbidden, "--out is a symbolic link"));
        }
        Ok(path)
    }

    pub(super) fn write_png(path: &Path, bytes: &[u8]) -> Result<(), CaptainError> {
        let w = || -> std::io::Result<()> {
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d)?;
            }
            std::fs::write(path, bytes)
        };
        w().map_err(|e| {
            err(
                ErrorCode::Internal,
                format!("writing {}: {e}", path.display()),
            )
        })
    }

    pub(super) async fn evidence(
        &self,
        p: EvidenceParams,
        call: &Call,
    ) -> Result<Value, CaptainError> {
        let s = self.tab_session(call, &p.tab).await?;
        let task = if is_agent(call) {
            let own = call.caller.run.as_ref().and_then(|r| r.task_id.clone());
            match (&p.task_id, own) {
                (Some(t), Some(o)) if self.store.query(|c| c.scope_task(t))?.id != o => {
                    return Err(err(
                        ErrorCode::Forbidden,
                        "agents record evidence on their own task",
                    ));
                }
                (_, Some(o)) => o,
                (_, None) => return Err(err(ErrorCode::Forbidden, "this run has no task")),
            }
        } else {
            let t = p.task_id.clone().unwrap_or_else(|| s.root.clone());
            let id = self.store.query(|c| c.scope_task(&t))?.id;
            if self.root_of(&id)? != s.root {
                return Err(err(
                    ErrorCode::Validation,
                    format!("{t} is not in this tab's task tree"),
                ));
            }
            id
        };
        let bytes = s.screenshot(&p.tab, false).await?;
        let stamp = self.rt.clock.now_iso().replace([':', '.'], "-");
        let path = self
            .opts
            .artifacts_dir
            .join(&task)
            .join(format!("{}-{stamp}.png", p.tab));
        Self::write_png(&path, &bytes)?;
        let (url, title) = s.where_is(&p.tab).await?;
        let mut text = format!("browser screenshot {} of {url} ({title})", path.display());
        if let Some(n) = p.note.as_deref().filter(|n| !n.is_empty()) {
            text = format!("{n}: {text}");
        }
        let lp = LogParams {
            id: task,
            kind: "evidence".into(),
            text,
        };
        let r = self.store.command(call, |c, ctx| c.task_log(ctx, &lp))?;
        Ok(json!({ "path": path.display().to_string(), "url": url, "seq": r.seq }))
    }
}
