//! Captain's protocol methods as MCP tools. The list is derived from the protocol snapshot, never
//! written by hand: a method is a tool exactly when the snapshot lets an `external` caller call it,
//! so a person-only method (plan approval, answering Luke's asks, verdicts, take-over, connectors,
//! the browser) can never appear here, whatever token the client holds.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use captain_protocol::{Api, ErrorBody, MethodSpec, Perm, Role};
use serde::Deserialize;
use serde_json::{Value, json};

/// The summaries `capi help` shows: the snapshot carries only the wire contract. Data, not code:
/// the daemon does not depend on the CLI crate.
const META_JSON: &str = include_str!("../../../captain-cli/cli-meta.json");
#[cfg(test)]
pub(crate) const META_JSON_FOR_TESTS: &str = META_JSON;

/// External methods that make no sense as a tool call: `events.wait` holds the call open for
/// minutes, which MCP clients time out on; `events.tail` covers the same need.
const NOT_TOOLS: [&str; 1] = ["events.wait"];

#[derive(Debug, Default, Deserialize)]
struct Meta {
    methods: BTreeMap<String, MethodMeta>,
}

#[derive(Debug, Default, Deserialize)]
struct MethodMeta {
    summary: String,
}

fn summary(method: &str) -> &'static str {
    static META: OnceLock<Meta> = OnceLock::new();
    // A test parses the file, so a broken one cannot ship.
    META.get_or_init(|| serde_json::from_str(META_JSON).unwrap_or_default())
        .methods
        .get(method)
        .map_or("", |m| m.summary.as_str())
}

/// MCP clients only accept `[A-Za-z0-9_-]` in tool names.
#[must_use]
pub fn tool_name(method: &str) -> String {
    method.replace('.', "_")
}

/// Whether a caller sees the method: reads always, writes only with a token.
fn exposed(spec: &MethodSpec, writes: bool) -> bool {
    match spec.perm.get(&Role::External) {
        Some(Perm::Any) => true,
        Some(Perm::Token) => writes,
        _ => false,
    }
}

fn tool_methods(writes: bool) -> Vec<(&'static str, &'static MethodSpec)> {
    let Ok(api) = Api::get() else {
        return Vec::new();
    };
    let mut out: Vec<_> = api
        .methods()
        .filter(|(name, spec)| !NOT_TOOLS.contains(name) && exposed(spec, writes))
        .collect();
    // Deterministic order keeps clients' prompt caches warm.
    out.sort_by_key(|(name, _)| *name);
    out
}

/// The `tools/list` entries for a caller.
#[must_use]
pub fn list(writes: bool) -> Vec<Value> {
    tool_methods(writes)
        .into_iter()
        .map(|(method, spec)| {
            let mut schema = spec.params.clone();
            if let Some(obj) = schema.as_object_mut() {
                obj.entry("type").or_insert_with(|| json!("object"));
            }
            let mut description = summary(method).to_owned();
            if spec.mutates {
                description.push_str(
                    " Changes Captain's state; allowed only inside the scope of your token.",
                );
            }
            json!({
                "name": tool_name(method),
                "title": method,
                "description": description,
                "inputSchema": schema,
                "annotations": {
                    "title": method,
                    "readOnlyHint": !spec.mutates,
                    "destructiveHint": spec.destructive,
                    "openWorldHint": false,
                },
            })
        })
        .collect()
}

/// The protocol method behind a tool name, if this caller may see it.
#[must_use]
pub fn method_of(tool: &str, writes: bool) -> Option<&'static str> {
    tool_methods(writes)
        .into_iter()
        .map(|(method, _)| method)
        .find(|m| tool_name(m) == tool)
}

/// A daemon answer as a `tools/call` result. A refusal is a tool error, not a JSON-RPC error: the
/// model reads it and can change course (MCP spec, tools: error handling).
#[must_use]
pub fn call_result(outcome: Result<Value, ErrorBody>) -> Value {
    match outcome {
        Ok(value) => {
            let text = serde_json::to_string_pretty(&value).unwrap_or_default();
            let mut result = json!({
                "content": [{"type": "text", "text": text}],
                "isError": false,
            });
            // Earlier MCP revisions only allow an object here.
            if value.is_object()
                && let Some(obj) = result.as_object_mut()
            {
                obj.insert("structuredContent".into(), value);
            }
            result
        }
        Err(e) => {
            let mut text = format!("{}: {}", e.code.as_str(), e.message);
            if let Some(hint) = &e.hint {
                text.push_str("\nhint: ");
                text.push_str(hint);
            }
            json!({
                "content": [{"type": "text", "text": text}],
                "isError": true,
            })
        }
    }
}
