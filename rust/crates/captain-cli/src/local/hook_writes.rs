//! `capi hook PreToolUse --writes-only <dir>`: a role that may change files in one directory only
//! (Captain: its drafts). dontAsk refused any other write by itself; auto mode approves every edit
//! in the working directory without asking its classifier, so this hook keeps the limit.

use std::path::{Component, Path};

use serde_json::{Value, json};

const REFUSED: &str = "Captain: you coordinate and never change files yourself; the only place \
you may write is your drafts directory. Start a worker task for a change.";

/// The decision for `payload`, or `None` to leave the call to Claude's own rules (a write inside
/// `dir`, or a tool that writes no file).
#[must_use]
pub fn output(payload: &Value, dir: &str) -> Option<String> {
    let input = payload.get("tool_input")?;
    let path = input
        .get("file_path")
        .or_else(|| input.get("notebook_path"))
        .and_then(Value::as_str);
    if path.is_some_and(|p| inside(Path::new(p), Path::new(dir))) {
        return None;
    }
    Some(
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": REFUSED,
        }})
        .to_string(),
    )
}

/// `path` is absolute, has no `..`, and lies under `dir`. A relative path is refused rather than
/// resolved: the hook does not know the agent's working directory for sure.
fn inside(path: &Path, dir: &Path) -> bool {
    dir.is_absolute()
        && path.is_absolute()
        && !path.components().any(|c| c == Component::ParentDir)
        && path.starts_with(dir)
        && path != dir
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn decide(tool: &str, input: &Value) -> Option<String> {
        let out = output(
            &json!({ "tool_name": tool, "tool_input": input }),
            "/h/.captain/captain/drafts",
        )?;
        let v: Value = serde_json::from_str(&out).unwrap();
        Some(
            v["hookSpecificOutput"]["permissionDecision"]
                .as_str()?
                .to_owned(),
        )
    }

    #[test]
    fn only_writes_inside_the_drafts_dir_pass() {
        let ok = json!({ "file_path": "/h/.captain/captain/drafts/plan.md" });
        assert_eq!(decide("Write", &ok), None);
        assert_eq!(decide("Edit", &ok), None);
        for bad in [
            json!({ "file_path": "/h/repos/app/src/main.rs" }),
            json!({ "file_path": "/h/.captain/captain/drafts/../config.json" }),
            json!({ "file_path": "/h/.captain/captain/drafts-x/a.md" }),
            json!({ "file_path": "/h/.captain/captain/drafts" }),
            json!({ "file_path": "drafts/plan.md" }),
            json!({ "notebook_path": "/h/repos/app/n.ipynb" }),
            json!({}),
        ] {
            assert_eq!(decide("Write", &bad).as_deref(), Some("deny"), "{bad}");
        }
        let anywhere = output(&json!({ "tool_input": ok }), "");
        assert!(
            anywhere.is_some(),
            "no directory given: nothing may be written"
        );
        assert_eq!(
            decide(
                "NotebookEdit",
                &json!({ "notebook_path": "/h/.captain/captain/drafts/n.ipynb" })
            ),
            None
        );
    }
}
