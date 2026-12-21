//! Splits a session's opening prompt into its parts for `task.report` (1.35.0): Claude Code's own
//! system prompt, each tool's definition, the skill list, sandbox rules, Captain's role prompt,
//! the brief. In the 12/21 benchmark most of a tree's cost was sessions reading that prompt, and a
//! skill list no session used cost more than the tools it never called.
//!
//! Claude Code 2.1.354 writes the first request as sent: `api-request-shape` lines carry its tools
//! and system prompt, `attachment` lines what it added before the first turn, `api-request-blob`
//! lines the messages. The format is Claude's own and undocumented, so every field is optional and
//! a log without a request shape gives no split at all. Only the total is exact: each part is
//! estimated from its text and scaled so the parts add up to it.

use serde_json::Value;

use crate::types::{ContextKind, ContextPart, SessionContext};

/// Attachment types before the first turn, and the name the report gives them.
const ATTACHMENTS: [(&str, &str); 8] = [
    ("skill_listing", "skill list"),
    ("sandbox_instructions", "sandbox rules"),
    ("agent_listing_delta", "subagent list"),
    ("auto_mode_rules", "auto-mode rules"),
    ("auto_mode", "auto-mode rules"),
    ("deferred_tools_delta", "deferred tool names"),
    ("mcp_instructions_delta", "MCP instructions"),
    ("hook_additional_context", "hook context"),
];

/// Rough tokens of a text: about four ASCII characters a token, CJK nearly one each. Only the
/// proportions matter; the sum is scaled to the exact total.
#[allow(clippy::cast_precision_loss)]
fn estimate(s: &str) -> f64 {
    let (ascii, other) = s.chars().fold((0usize, 0usize), |(a, o), c| {
        if c.is_ascii() { (a + 1, o) } else { (a, o + 1) }
    });
    ascii as f64 / 4.0 + other as f64 * 0.9
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .filter(|x| x.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|x| x.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The text as it was actually sent, when the line records it.
fn rendered(rec: &Value) -> Option<String> {
    let r = rec.get("rendered")?;
    let items = match r {
        Value::Array(a) => a.clone(),
        other => vec![other.clone()],
    };
    Some(
        items
            .iter()
            .map(|x| match x {
                Value::String(s) => s.clone(),
                o => o.get("content").map(text_of).unwrap_or_default(),
            })
            .collect(),
    )
}

fn attachment_text(rec: &Value, a: &Value) -> String {
    if let Some(t) = rendered(rec) {
        return t;
    }
    for k in ["content", "text"] {
        if let Some(v) = a.get(k) {
            let t = text_of(v);
            if !t.is_empty() {
                return t;
            }
        }
    }
    a.get("addedLines").map(text_of_lines).unwrap_or_default()
}

fn text_of_lines(v: &Value) -> String {
    v.as_array()
        .map(|l| {
            l.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

fn usage_in(u: &Value) -> u64 {
    let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
    n("input_tokens") + n("cache_creation_input_tokens") + n("cache_read_input_tokens")
}

#[derive(Default)]
struct Reader {
    shape: Option<Value>,
    role: Option<String>,
    brief: Option<String>,
    blobs: f64,
    atts: Vec<(&'static str, f64)>,
    first_id: Option<String>,
    first_tokens: u64,
    out: SessionContext,
}

impl Reader {
    fn line(&mut self, rec: &Value) {
        if rec.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            return;
        }
        let before = self.first_id.is_none();
        match rec.get("type").and_then(Value::as_str) {
            Some("assistant") => self.assistant(rec),
            Some("api-request-shape") if self.shape.is_none() => {
                self.shape = rec.get("shape").cloned();
            }
            Some("api-request-blob") if before => {
                let c = rec.get("message").and_then(|m| m.get("content"));
                self.blobs += c.map_or(0.0, |c| estimate(&text_of(c)));
            }
            Some("user") if before && self.brief.is_none() => {
                let c = rec.get("message").and_then(|m| m.get("content"));
                self.brief = c.map(text_of);
            }
            Some("attachment") => self.attachment(rec, before),
            _ => {}
        }
    }

    fn assistant(&mut self, rec: &Value) {
        let Some(m) = rec.get("message") else { return };
        if m.get("model").and_then(Value::as_str) == Some("<synthetic>") {
            return;
        }
        let id = m.get("id").and_then(Value::as_str).unwrap_or_default();
        if let Some(u) = m.get("usage") {
            if self.first_id.is_none() {
                self.first_id = Some(id.to_owned());
            }
            // Each line of a streamed reply repeats the usage so far: the largest, never a sum.
            if self.first_id.as_deref() == Some(id) {
                self.first_tokens = self.first_tokens.max(usage_in(u));
            }
        }
        let items = m.get("content").and_then(Value::as_array);
        for c in items.into_iter().flatten() {
            if c.get("type").and_then(Value::as_str) != Some("tool_use") {
                continue;
            }
            let Some(name) = c.get("name").and_then(Value::as_str) else {
                continue;
            };
            *self.out.tools_called.entry(name.to_owned()).or_default() += 1;
            let skill = c.get("input").and_then(|i| i.get("skill"));
            if let (true, Some(s)) = (name == "Skill", skill.and_then(Value::as_str)) {
                *self.out.skills_used.entry(s.to_owned()).or_default() += 1;
            }
        }
    }

    fn attachment(&mut self, rec: &Value, before: bool) {
        let Some(a) = rec.get("attachment") else {
            return;
        };
        let kind = a.get("type").and_then(Value::as_str).unwrap_or_default();
        if kind == "prompt_snapshot" {
            // Captain's --append-system-prompt is the last block.
            let last = a
                .get("systemPrompt")
                .and_then(Value::as_array)
                .and_then(|p| p.last());
            if self.role.is_none() {
                self.role = last.and_then(Value::as_str).map(str::to_owned);
            }
            return;
        }
        if kind == "skill_listing" && self.out.skills_listed.is_empty() {
            self.out.skills_listed = a
                .get("names")
                .and_then(Value::as_array)
                .map(|n| {
                    n.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
        }
        let Some((_, name)) = ATTACHMENTS.iter().find(|(k, _)| *k == kind) else {
            return;
        };
        if !before {
            return;
        }
        let est = estimate(&attachment_text(rec, a));
        match self.atts.iter_mut().find(|(n, _)| n == name) {
            Some((_, v)) => *v += est,
            None => self.atts.push((name, est)),
        }
    }

    fn finish(mut self) -> Option<SessionContext> {
        let shape = self.shape.take()?;
        if self.first_tokens == 0 {
            return None;
        }
        let mut raw: Vec<(ContextKind, String, f64)> = Vec::new();
        for t in shape
            .get("tools")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let name = t.get("name").and_then(Value::as_str).unwrap_or("?");
            raw.push((ContextKind::Tool, name.to_owned(), estimate(&t.to_string())));
        }
        let system: String = shape.get("system").map(text_of).unwrap_or_default();
        let whole = estimate(&system);
        let role = self.role.as_deref().map_or(0.0, estimate).min(whole);
        raw.push((
            ContextKind::System,
            "Claude Code system prompt".into(),
            whole - role,
        ));
        raw.push((ContextKind::Role, "Captain role prompt".into(), role));
        let mut added = 0.0;
        for (name, est) in &self.atts {
            added += est;
            raw.push((ContextKind::Attachment, (*name).to_owned(), *est));
        }
        let brief = self.brief.as_deref().map_or(0.0, estimate);
        raw.push((ContextKind::Brief, "brief".into(), brief));
        let other = (self.blobs - added - brief).max(0.0);
        raw.push((ContextKind::Other, "other reminders".into(), other));
        raw.retain(|(_, _, v)| *v > 0.0);
        let sum: f64 = raw.iter().map(|(_, _, v)| v).sum();
        if sum <= 0.0 {
            return None;
        }
        #[allow(clippy::cast_precision_loss)]
        let scale = self.first_tokens as f64 / sum;
        let mut parts: Vec<ContextPart> = raw
            .into_iter()
            .map(|(kind, name, v)| ContextPart {
                kind,
                name,
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                tokens: (v * scale).round() as u64,
            })
            .collect();
        // Rounding must not make the parts disagree with the exact total.
        let got: u64 = parts.iter().map(|p| p.tokens).sum();
        if let Some(big) = parts.iter_mut().max_by_key(|p| p.tokens) {
            big.tokens = (big.tokens + self.first_tokens).saturating_sub(got);
        }
        self.out.tokens = self.first_tokens;
        self.out.parts = parts;
        Some(self.out)
    }
}

/// The opening prompt of a Claude Code session, split into parts; `None` when the log does not
/// record the request it sent.
#[must_use]
pub fn context(log: &str) -> Option<SessionContext> {
    let mut r = Reader::default();
    for line in log.lines() {
        if let Ok(rec) = serde_json::from_str::<Value>(line) {
            r.line(&rec);
        }
    }
    r.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;

    fn log(lines: &[Value]) -> String {
        lines
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn reply(id: &str, read: u64, content: &Value) -> Value {
        json!({"type": "assistant", "message": {"id": id, "model": "claude-sonnet-5-6", "content": content,
            "usage": {"input_tokens": 3, "cache_creation_input_tokens": read, "cache_read_input_tokens": 0, "output_tokens": 10}}})
    }

    #[test]
    fn the_opening_prompt_splits_into_parts_that_add_up_to_the_exact_total() {
        let text = log(&[
            json!({"type": "api-request-shape", "shape": {
                "tools": [{"name": "Bash", "description": "x".repeat(400)}, {"name": "Grep", "description": "y".repeat(800)}],
                "system": [{"type": "text", "text": "base ".repeat(200)}, {"type": "text", "text": "ROLE".repeat(100)}]}}),
            json!({"type": "attachment", "attachment": {"type": "prompt_snapshot", "systemPrompt": ["base", "ROLE".repeat(100)]}}),
            json!({"type": "attachment", "attachment": {"type": "skill_listing", "names": ["pdf", "docx"], "content": "s".repeat(600)},
                "rendered": [{"content": "s".repeat(640)}]}),
            json!({"type": "user", "message": {"content": "do the thing ".repeat(20)}}),
            json!({"type": "api-request-blob", "message": {"role": "user", "content": [{"type": "text", "text": "z".repeat(2000)}]}}),
            reply("m1", 5_000, &json!([{"type": "text", "text": "ok"}])),
            reply(
                "m1",
                5_000,
                &json!([{"type": "tool_use", "name": "Bash", "input": {"command": "ls"}}]),
            ),
            // Later attachments are not part of the opening prompt.
            json!({"type": "attachment", "attachment": {"type": "hook_additional_context", "content": ["h".repeat(4000)]}}),
            reply(
                "m2",
                9_000,
                &json!([{"type": "tool_use", "name": "Skill", "input": {"skill": "pdf"}}]),
            ),
            json!({"type": "assistant", "isSidechain": true, "message": {"id": "s1", "content": [{"type": "tool_use", "name": "Grep"}]}}),
        ]);
        let c = context(&text).unwrap();
        assert_eq!(c.tokens, 5_003);
        assert_eq!(c.parts.iter().map(|p| p.tokens).sum::<u64>(), 5_003);
        let names: Vec<&str> = c.parts.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Bash",
                "Grep",
                "Claude Code system prompt",
                "Captain role prompt",
                "skill list",
                "brief",
                "other reminders"
            ]
        );
        let grep = c.parts[1].tokens;
        assert!(grep > c.parts[0].tokens, "{:?}", c.parts);
        assert_eq!(
            c.tools_called,
            BTreeMap::from([("Bash".into(), 1), ("Skill".into(), 1)])
        );
        assert_eq!(c.skills_listed, ["pdf", "docx"]);
        assert_eq!(c.skills_used, BTreeMap::from([("pdf".into(), 1)]));
    }

    #[test]
    fn a_log_without_the_request_shape_gives_no_split() {
        let text = log(&[reply("m1", 5_000, &json!([]))]);
        assert_eq!(context(&text), None);
        assert_eq!(context("not json\n"), None);
    }
}
