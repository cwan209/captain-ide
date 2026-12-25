//! Tools of the Antigravity CLI (`agy`, 1.6.4), which runs Gemini, under the names that everything
//! here knows: Claude's. For `capi hook`, the adapter and the check tab, which all read its calls.

use serde_json::{Map, Value, json};

/// A tool call as Claude would name it.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub name: String,
    pub input: Value,
}

impl Call {
    /// What the call is about: its command, file or address.
    #[must_use]
    pub fn subject(&self) -> Option<&str> {
        ["command", "file_path", "url", "query", "description"]
            .iter()
            .find_map(|k| self.input.get(k)?.as_str())
    }
}

/// agy's name, Claude's, and the arguments that have another name there.
type Known = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

const KNOWN: [Known; 6] = [
    ("run_command", "Bash", &[("CommandLine", "command")]),
    ("read_file", "Read", &[("Path", "file_path")]),
    (
        "write_file",
        "Write",
        &[("Path", "file_path"), ("Content", "content")],
    ),
    (
        "edit_file",
        "Edit",
        &[
            ("Path", "file_path"),
            ("Target", "old_string"),
            ("Replacement", "new_string"),
        ],
    ),
    ("search_web", "WebSearch", &[]),
    ("read_url", "WebFetch", &[("Url", "url")]),
];

/// `{"name", "args"}` of a hook or of the session's log. A tool without a counterpart keeps its
/// name and arguments.
#[must_use]
pub fn call(raw: &Value) -> Option<Call> {
    let name = raw["name"].as_str()?;
    let args = raw["args"].as_object().cloned().unwrap_or_default();
    let Some((_, claudes, renamed)) = KNOWN.iter().find(|(n, ..)| *n == name) else {
        return Some(Call {
            name: name.to_owned(),
            input: Value::Object(args),
        });
    };
    let mut input: Map<String, Value> = args
        .into_iter()
        .map(|(k, v)| match renamed.iter().find(|(n, _)| *n == k) {
            Some((_, to)) => ((*to).to_owned(), v),
            None => (k, v),
        })
        .collect();
    if name == "run_command" {
        // What agy has the model say about the command, and its way out of the sandbox.
        if let Some(why) = input.remove("toolSummary") {
            input.insert("description".to_owned(), why);
        }
        if input.remove("BypassSandbox") == Some(json!(true)) {
            input.insert("dangerouslyDisableSandbox".to_owned(), json!(true));
        }
    }
    Some(Call {
        name: (*claudes).to_owned(),
        input: Value::Object(input),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_call_reads_as_claudes() {
        let of = |name: &str, args: Value| {
            let c = call(&json!({ "name": name, "args": args })).unwrap();
            (c.name, c.input)
        };
        let args = json!({ "CommandLine": "ls", "BypassSandbox": true, "toolSummary": "look" });
        let input =
            json!({ "command": "ls", "dangerouslyDisableSandbox": true, "description": "look" });
        assert_eq!(of("run_command", args), ("Bash".to_owned(), input));
        assert_eq!(
            of("write_file", json!({ "Path": "/w/a", "Content": "x" })),
            (
                "Write".to_owned(),
                json!({ "file_path": "/w/a", "content": "x" })
            )
        );
        let own = json!({ "Prompt": "p" });
        let same = ("invoke_subagent".to_owned(), own.clone());
        assert_eq!(of("invoke_subagent", own), same);
    }
}
