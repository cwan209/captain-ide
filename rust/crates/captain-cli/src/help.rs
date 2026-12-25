//! `capi help`, `capi <cmd> --help`, `capi schema`.

use captain_protocol::{Api, CaptainError, MethodSpec, PROTOCOL_VERSION, Perm, Role};
use serde_json::{Map, Value, json};

use crate::args::command_spec;
use crate::commands::{Command, CommandTable};
use crate::fields::{ValueKind, type_label};
use crate::meta::method_meta;

#[derive(Debug, Clone)]
pub struct LocalCommandInfo {
    pub path: &'static [&'static str],
    pub summary: &'static str,
    pub usage: &'static str,
}

/// `capi help --json`: every command, the method behind it and who may call it (§10.3).
#[must_use]
pub fn help_index(table: &CommandTable, local: &[LocalCommandInfo]) -> Value {
    let mut commands: Vec<Value> = table
        .commands
        .iter()
        .map(|c| {
            let meta = method_meta(&c.method);
            json!({
                "command": format!("capi {}", c.path.join(" ")),
                "method": c.method,
                "summary": meta.summary,
                "mutates": c.spec.mutates,
                "destructive": c.spec.destructive,
                "perm": perm_json(c),
                "examples": meta.examples,
            })
        })
        .collect();
    commands.extend(local.iter().map(|l| {
        json!({
            "command": format!("capi {}", l.path.join(" ")),
            "method": null,
            "summary": l.summary,
            "usage": l.usage,
        })
    }));
    json!({"protocol": PROTOCOL_VERSION, "commands": commands})
}

fn perm_json(c: &Command) -> Value {
    perm_map(c.spec)
}

fn perm_map(spec: &MethodSpec) -> Value {
    Value::Object(
        spec.perm
            .iter()
            .map(|(r, p)| {
                (
                    role_name(*r).to_owned(),
                    Value::String(perm_name(*p).to_owned()),
                )
            })
            .collect(),
    )
}

const fn role_name(r: Role) -> &'static str {
    match r {
        Role::User => "user",
        Role::Captain => "captain",
        Role::Leader => "leader",
        Role::Worker => "worker",
        Role::Verifier => "verifier",
        Role::External => "external",
    }
}

const fn perm_name(p: Perm) -> &'static str {
    match p {
        Perm::Any => "any",
        Perm::Subtree => "subtree",
        Perm::OwnTask => "own_task",
        Perm::OwnRun => "own_run",
        Perm::RoutedToMe => "routed_to_me",
        Perm::Token => "token",
    }
}

#[must_use]
pub fn starts_with(path: &[&str], words: &[String]) -> bool {
    words.len() <= path.len() && path.iter().zip(words).all(|(p, w)| p == w)
}

#[must_use]
pub fn help_text(table: &CommandTable, local: &[LocalCommandInfo], words: &[String]) -> String {
    let cmds = table.under(words);
    let mut lines = vec![
        if words.is_empty() {
            "capi: drive Quoll from the command line. Every UI action is a command here.".into()
        } else {
            format!("capi {}:", words.join(" "))
        },
        String::new(),
    ];
    let width = cmds
        .iter()
        .map(|c| c.path.join(" ").len())
        .max()
        .unwrap_or(0);
    for c in &cmds {
        lines.push(format!(
            "  capi {:width$}  {}",
            c.path.join(" "),
            method_meta(&c.method).summary
        ));
    }
    if words.is_empty() {
        lines.push(String::new());
    }
    // `capi help task` left out `capi task open`, and `capi help doctor` listed nothing.
    for l in local.iter().filter(|l| starts_with(l.path, words)) {
        lines.push(format!("  {}\n      {}", l.usage, l.summary));
    }
    if words.is_empty() {
        lines.extend(
            [
                "",
                "Global options: --json (envelope {ok,data}|{ok:false,error}), --help, --dry-run, --yes,",
                "  --idempotency-key <k>, --fields a,b, --params <json>.",
                "Exit codes: 0 ok, 2 usage, 3 not found, 4 conflict, 5 forbidden, 6 daemon unavailable,",
                "  7 invalid params, 8 timed out (resume with the cursor), 9 needs --yes.",
            ]
            .map(str::to_owned),
        );
    }
    lines.join("\n")
}

pub fn command_help(cmd: &Command) -> Result<String, CaptainError> {
    let spec = command_spec(cmd)?;
    let meta = method_meta(&cmd.method);
    let pos: Vec<String> = spec
        .positional
        .iter()
        .map(|(k, f)| {
            if matches!(f.value, ValueKind::Array { .. }) {
                format!("<{k}>...")
            } else if f.optional {
                format!("[{k}]")
            } else {
                format!("<{k}>")
            }
        })
        .collect();
    let mut usage_words = cmd.path.clone();
    usage_words.extend(pos);
    let mut lines = vec![
        format!("capi {} [options]", usage_words.join(" ")),
        String::new(),
        meta.summary.clone(),
        String::new(),
    ];
    // Names and addresses a person makes up: say the rule before the daemon refuses it (#258).
    let rules: Vec<String> = spec
        .positional
        .iter()
        .filter_map(|(k, f)| value_rule(&f.base).map(|r| format!("  <{k}>  {r}")))
        .collect();
    if !rules.is_empty() {
        lines.push("Arguments:".into());
        lines.extend(rules);
        lines.push(String::new());
    }
    let flags: Vec<_> = spec
        .flags
        .iter()
        .filter(|f| !spec.positional.iter().any(|(k, _)| *k == f.name))
        .collect();
    if !flags.is_empty() {
        lines.push("Options:".into());
        for f in flags {
            let ty = if f.file {
                "path|-".to_owned()
            } else if f.duration {
                "duration".to_owned()
            } else {
                type_label(&f.field.value)
            };
            let target = f.target.join(".");
            let opt = if f.field.optional || f.file || f.duration || f.target.len() > 1 {
                ""
            } else {
                " (required)"
            };
            let arrow = if f.name.replace('-', "") == target.to_lowercase().replace('.', "") {
                String::new()
            } else {
                format!("  → {target}")
            };
            let rule = value_rule(&f.field.base).map_or_else(String::new, |r| format!("  {r}"));
            lines.push(format!("  --{} <{ty}>{opt}{arrow}{rule}", f.name));
        }
        lines.push(String::new());
    }
    if cmd.spec.mutates {
        let dry_run = captain_protocol::api::has_dry_run(&cmd.method);
        let key = captain_protocol::api::takes_idempotency_key(&cmd.method);
        lines.push(
            match (dry_run, key) {
                (true, true) => "Changes state: supports --dry-run and --idempotency-key.",
                (true, false) => "Changes state: supports --dry-run (no --idempotency-key).",
                (false, true) => "Changes state: supports --idempotency-key (no --dry-run).",
                (false, false) => "Changes state: no --dry-run, no --idempotency-key.",
            }
            .into(),
        );
    }
    if cmd.spec.destructive {
        lines.push("Destructive: requires --yes.".into());
    }
    let callers: Vec<String> = cmd
        .spec
        .perm
        .iter()
        .map(|(role, perm)| format!("{}({})", role_name(*role), perm_name(*perm)))
        .collect();
    lines.push(format!(
        "Method: {}. Callers: {}.",
        cmd.method,
        callers.join(", ")
    ));
    lines.push(String::new());
    lines.push("Examples:".into());
    for ex in &meta.examples {
        lines.push(format!("  {ex}"));
    }
    Ok(lines.join("\n"))
}

/// `capi schema [noun|method]`: the params and result JSON Schemas of the snapshot (§10.3).
pub fn schema_of(api: &Api, filter: Option<&str>) -> Result<Value, CaptainError> {
    let mut methods = Map::new();
    for (name, spec) in api.methods() {
        let keep = filter.is_none_or(|f| name == f || name.starts_with(&format!("{f}.")));
        if !keep {
            continue;
        }
        methods.insert(
            name.to_owned(),
            json!({
                "summary": method_meta(name).summary,
                "mutates": spec.mutates,
                "destructive": spec.destructive,
                "perm": perm_map(spec),
                "command": format!("capi {}", api.cli_path(name)?.join(" ")),
                "params": spec.params,
                "result": spec.result,
            }),
        );
    }
    Ok(json!({"protocol": PROTOCOL_VERSION, "methods": methods}))
}

/// The rule behind a string field's pattern (or each array item's), in words. Ids are left out:
/// they are copied from other output, not typed from scratch.
fn value_rule(schema: &Value) -> Option<&'static str> {
    let pattern = schema
        .get("pattern")
        .or_else(|| schema.get("items").and_then(|i| i.get("pattern")))
        .and_then(Value::as_str)?;
    if pattern == "^[a-z]{1,2}_[0-9a-f]{4,32}$" {
        return None;
    }
    captain_protocol::api::pattern_rule(pattern)
}
