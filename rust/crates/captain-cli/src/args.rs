//! Command-line words → method params (TS `packages/cli/src/args.ts`, same flags and rules).

use std::collections::HashSet;

use captain_protocol::{Api, CaptainError, ErrorCode};
use serde_json::{Map, Value, json};

use crate::commands::Command;
use crate::fields::{FieldInfo, ValueKind, describe_field, kebab, object_shape};
use crate::file_args::{Given, read_file_arg, twice};

/// Flags every command understands; they are not method params.
#[derive(Debug, Clone, Default)]
#[allow(clippy::struct_excessive_bools)] // independent switches, as on the command line
pub struct GlobalOpts {
    pub json: bool,
    pub help: bool,
    pub dry_run: bool,
    pub yes: bool,
    pub idempotency_key: Option<String>,
    /// Raw JSON params, merged under the flags (`capi call`, and an escape hatch everywhere).
    pub params: Option<String>,
    /// Keep only these fields of listed objects in the output.
    pub fields: Option<Vec<String>>,
}

/// Reads `--x-file` arguments. Injected in tests.
pub trait Files {
    fn read_file(&self, path: &str) -> std::io::Result<String>;
    fn read_stdin(&self) -> std::io::Result<String>;
}

#[derive(Debug, Clone)]
pub struct Flag {
    pub name: String,
    /// `[param]` or `[param, nested]`: nested object params expose their fields as flags.
    pub target: Vec<String>,
    pub field: FieldInfo,
    /// `--timeout 90s` for `timeoutMs`.
    pub duration: bool,
    /// `--brief-file path|-` for `brief`.
    pub file: bool,
}

#[derive(Debug, Clone)]
pub struct CommandSpec {
    pub positional: Vec<(String, FieldInfo)>,
    pub flags: Vec<Flag>,
}

impl CommandSpec {
    #[must_use]
    pub fn flag(&self, name: &str) -> Option<&Flag> {
        self.flags.iter().find(|f| f.name == name)
    }
}

pub fn usage(message: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Usage, message)
}

fn split_flag(tok: &str) -> (&str, Option<&str>) {
    if !tok.starts_with("--") {
        return (tok, None);
    }
    tok.split_once('=')
        .map_or((tok, None), |(n, v)| (n, Some(v)))
}

/// Split off the global flags. They may appear anywhere, so `capi task tree --json` and
/// `capi --json task tree` both work. Everything after `--` is left alone.
pub fn extract_globals(
    argv: &[String],
    json_env: bool,
) -> Result<(GlobalOpts, Vec<String>), CaptainError> {
    // Agents get CAP_OUTPUT=json from the daemon (§10.3), so they always see the envelope.
    let mut g = GlobalOpts {
        json: json_env,
        ..GlobalOpts::default()
    };
    let mut rest = Vec::new();
    let mut i = 0;
    while i < argv.len() {
        let tok = &argv[i];
        if tok == "--" {
            rest.extend(argv[i..].iter().cloned());
            break;
        }
        let (name, inline) = split_flag(tok);
        let mut value = || -> Result<String, CaptainError> {
            if let Some(v) = inline {
                return Ok(v.to_owned());
            }
            i += 1;
            argv.get(i)
                .cloned()
                .ok_or_else(|| usage(format!("{name} needs a value")))
        };
        match name {
            "--json" => g.json = true,
            "--help" | "-h" => g.help = true,
            "--dry-run" => g.dry_run = true,
            "--yes" | "-y" => g.yes = true,
            "--idempotency-key" => g.idempotency_key = Some(value()?),
            "--params" => g.params = Some(value()?),
            "--fields" => {
                g.fields = Some(
                    value()?
                        .split(',')
                        .map(str::trim)
                        .filter(|f| !f.is_empty())
                        .map(str::to_owned)
                        .collect(),
                );
            }
            _ => rest.push(tok.clone()),
        }
        i += 1;
    }
    Ok((g, rest))
}

/// Positional params and flags from the params schema plus the method's CLI annotations.
pub fn command_spec(cmd: &Command) -> Result<CommandSpec, CaptainError> {
    let shape = object_shape(&cmd.spec.params).unwrap_or_default();
    let mut flags: Vec<Flag> = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |flag: Flag| {
        if seen.insert(flag.name.clone()) {
            flags.push(flag);
        }
    };
    for (key, schema, optional) in &shape {
        let field = describe_field(schema, *optional);
        add(Flag {
            name: kebab(key),
            target: vec![key.clone()],
            field: field.clone(),
            duration: false,
            file: false,
        });
        if field.value == ValueKind::Number && key.len() > 2 && key.ends_with("Ms") {
            add(Flag {
                name: kebab(&key[..key.len() - 2]),
                target: vec![key.clone()],
                field,
                duration: true,
                file: false,
            });
        }
    }
    for key in &cmd.spec.cli.file_args {
        if let Some((_, schema, optional)) = shape.iter().find(|(k, _, _)| k == key) {
            add(Flag {
                name: format!("{}-file", kebab(key)),
                target: vec![key.clone()],
                field: describe_field(schema, *optional),
                duration: false,
                file: true,
            });
        }
    }
    // Aliases point at flags already added above; collect first, then add.
    let aliased: Vec<Flag> = cmd
        .spec
        .cli
        .aliases
        .iter()
        .filter_map(|(alias, key)| {
            let target = flags.iter().find(|f| f.name == kebab(key))?;
            Some(Flag {
                name: kebab(alias),
                ..target.clone()
            })
        })
        .collect();
    for f in aliased {
        if !flags.iter().any(|g| g.name == f.name) {
            flags.push(f);
        }
    }
    // One level of nesting: `capi task set t_1 --intent verify` fills patch.intent. A nested name
    // that collides with a top-level one is reachable only through JSON (`--patch '{...}'`).
    for (key, schema, _) in &shape {
        let Some(nested) = object_shape(schema) else {
            continue;
        };
        for (sub, sub_schema, optional) in nested {
            if !flags.iter().any(|g| g.name == kebab(&sub)) {
                flags.push(Flag {
                    name: kebab(&sub),
                    target: vec![key.clone(), sub],
                    field: describe_field(&sub_schema, optional),
                    duration: false,
                    file: false,
                });
            }
        }
    }
    let positional = cmd
        .spec
        .cli
        .positional
        .iter()
        .map(|key| {
            shape
                .iter()
                .find(|(k, _, _)| k == key)
                .map(|(_, s, o)| (key.clone(), describe_field(s, *o)))
                .ok_or_else(|| {
                    CaptainError::new(
                        ErrorCode::Internal,
                        format!("{}: positional \"{key}\" is not a param", cmd.method),
                    )
                })
        })
        .collect::<Result<_, _>>()?;
    Ok(CommandSpec { positional, flags })
}

/// Turn command-line words into params. Only shapes the input; the method's schema validates it
/// afterwards, so error messages about values come from one place.
pub fn parse_params(
    cmd: &Command,
    words: &[String],
    globals: &GlobalOpts,
    files: &dyn Files,
) -> Result<Value, CaptainError> {
    let spec = command_spec(cmd)?;
    let mut params = match &globals.params {
        Some(raw) => parse_json_params(raw)?,
        None => Map::new(),
    };
    let mut positional: Vec<String> = Vec::new();
    let mut given = Given::default();
    let mut i = 0;
    while i < words.len() {
        let tok = &words[i];
        if tok == "--" {
            positional.extend(words[i + 1..].iter().cloned());
            break;
        }
        if !tok.starts_with("--") {
            positional.push(tok.clone());
            i += 1;
            continue;
        }
        let (raw_name, inline) = split_flag(tok);
        let name = &raw_name[2..];
        let mut negated = false;
        let mut flag = spec.flag(name);
        if flag.is_none()
            && let Some(pos) = name.strip_prefix("no-").and_then(|n| spec.flag(n))
            && pos.field.value == ValueKind::Boolean
        {
            flag = Some(pos);
            negated = true;
        }
        let flag = flag.ok_or_else(|| unknown_flag(cmd, &spec, raw_name))?;
        let again = given.note(flag)?;

        let mut value = flag_value(
            flag,
            &FlagToken {
                raw_name,
                inline,
                negated,
            },
            words,
            &mut i,
            &params,
            files,
        )?;
        if again && let Some(prev) = get_in(&params, &flag.target) {
            value = twice(flag, prev, value)?;
        }
        set_in(&mut params, &flag.target, value);
        i += 1;
    }

    if positional.len() > spec.positional.len() {
        let extra = positional[spec.positional.len()..].join(" ");
        let hint = if spec.positional.is_empty() {
            format!(
                "{} takes no positional arguments; quote text that contains spaces.",
                cmd.method
            )
        } else {
            format!(
                "positional: {}; quote text that contains spaces.",
                spec.positional
                    .iter()
                    .map(|(k, _)| format!("<{k}>"))
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        };
        return Err(usage(format!("unexpected argument: {extra}")).with_hint(hint));
    }
    for (raw, (key, field)) in positional.iter().zip(&spec.positional) {
        let v = coerce(field, raw, &format!("<{key}>"))?;
        // `comment add t_root --task-id t_child` used to land on t_root without a word (Mac mini
        // 12/21): two different values for one param are refused, not silently overwritten.
        if let Some(prev) = params.get(key)
            && *prev != v
        {
            return Err(usage(format!("<{key}> given twice: {raw} and {prev}"))
                .with_hint(format!("give <{key}> once, as the positional argument")));
        }
        params.insert(key.clone(), v);
    }
    Ok(Value::Object(params))
}

struct FlagToken<'a> {
    raw_name: &'a str,
    inline: Option<&'a str>,
    negated: bool,
}

/// The value of one flag; advances `i` past the words it takes.
fn flag_value(
    flag: &Flag,
    tok: &FlagToken<'_>,
    words: &[String],
    i: &mut usize,
    params: &Map<String, Value>,
    files: &dyn Files,
) -> Result<Value, CaptainError> {
    let FlagToken {
        raw_name,
        inline,
        negated,
    } = *tok;
    Ok(match &flag.field.value {
        ValueKind::Boolean if !flag.file => {
            let next = words.get(*i + 1).map(String::as_str);
            if let Some(v) = inline {
                Value::Bool(parse_bool(v, raw_name)?)
            } else if !negated && matches!(next, Some("true" | "false")) {
                // `--on true` reads as the person meant it; only the literal words, so a
                // positional argument after a bare switch is never taken.
                *i += 1;
                Value::Bool(next == Some("true"))
            } else {
                Value::Bool(!negated)
            }
        }
        ValueKind::Array {
            element,
            element_schema,
        } if !flag.file => {
            let mut tokens = Vec::new();
            if let Some(v) = inline {
                tokens.push(v.to_owned());
            } else {
                // Greedy: `--any r_1:idle a_2:answered` takes words until the next flag.
                while words.get(*i + 1).is_some_and(|w| !w.starts_with("--")) {
                    *i += 1;
                    tokens.push(words[*i].clone());
                }
            }
            if tokens.is_empty() {
                return Err(usage(format!("{raw_name} needs at least one value")));
            }
            let mut items = match get_in(params, &flag.target) {
                Some(Value::Array(prev)) => prev.clone(),
                _ => Vec::new(),
            };
            for t in &tokens {
                items.extend(array_items(element, element_schema, t, raw_name)?);
            }
            Value::Array(items)
        }
        _ => {
            let raw = if let Some(v) = inline {
                v.to_owned()
            } else {
                *i += 1;
                words
                    .get(*i)
                    .cloned()
                    .ok_or_else(|| usage(format!("{raw_name} needs a value")))?
            };
            let raw = if flag.file {
                read_file_arg(files, &raw, raw_name)?
            } else {
                raw
            };
            if flag.duration {
                json!(parse_duration(&raw, raw_name)?)
            } else {
                coerce(&flag.field, &raw, raw_name)?
            }
        }
    })
}

/// Validate shaped params against the method's schema; field errors exit 7 (§10.3).
pub fn validate_params(api: &Api, cmd: &Command, params: &Value) -> Result<(), CaptainError> {
    let Err(e) = api.check_params(&cmd.method, params) else {
        return Ok(());
    };
    let issues: Vec<Value> = e
        .body
        .data
        .as_ref()
        .and_then(Value::as_array)
        .map(|errs| {
            errs.iter()
                .map(|i| {
                    let path = i
                        .get("path")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim_start_matches('/')
                        .replace('/', ".");
                    let message = i
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("invalid");
                    json!({"path": path, "message": message})
                })
                .collect()
        })
        .unwrap_or_default();
    let (path, message) = issues
        .first()
        .map(|i| {
            (
                i["path"].as_str().unwrap_or("").to_owned(),
                i["message"].as_str().unwrap_or("invalid").to_owned(),
            )
        })
        .unwrap_or_default();
    let where_ = if path.is_empty() {
        String::new()
    } else {
        format!("{path}: ")
    };
    Err(CaptainError::new(
        ErrorCode::Validation,
        format!("invalid params for {}: {where_}{message}", cmd.method),
    )
    .with_hint(format!("see `capi {} --help`", cmd.path.join(" ")))
    .with_data(json!({"issues": issues})))
}

/// `r_42ab:idle,exited` → `{kind: run, id: r_42ab, states: [idle, exited]}`, for any schema that is
/// a wait condition (a union of `{kind, id, states}` objects). Anything else is given as JSON.
fn is_wait_condition(schema: &Value) -> bool {
    schema
        .get("oneOf")
        .or_else(|| schema.get("anyOf"))
        .and_then(Value::as_array)
        .is_some_and(|alts| {
            !alts.is_empty()
                && alts.iter().all(|a| {
                    ["kind", "id", "states"]
                        .iter()
                        .all(|k| a.get("properties").and_then(|p| p.get(k)).is_some())
                })
        })
}

fn wait_condition(token: &str) -> Result<Value, CaptainError> {
    if token.starts_with('{') {
        return parse_json(token, "--any");
    }
    let bad = || {
        usage(format!("cannot read wait condition \"{token}\"")).with_hint(
            "write <run id>:<state>[,<state>], <ask id>:<state> or <trial id>:<state>, e.g. r_42ab:idle a_13ef:answered tr_4c1d:done",
        )
    };
    let (id, states) = token.rsplit_once(':').ok_or_else(bad)?;
    let kind = match id.split_once('_').map(|(p, _)| p) {
        Some("r") => "run",
        Some("a") => "ask",
        Some("tr") => "trial",
        _ => return Err(bad()),
    };
    let states: Vec<&str> = states.split(',').filter(|s| !s.is_empty()).collect();
    Ok(json!({"kind": kind, "id": id, "states": states}))
}

fn array_items(
    element: &ValueKind,
    element_schema: &Value,
    tok: &str,
    flag: &str,
) -> Result<Vec<Value>, CaptainError> {
    if is_wait_condition(element_schema) {
        return Ok(vec![wait_condition(tok)?]);
    }
    match element {
        ValueKind::String => Ok(vec![Value::String(tok.to_owned())]),
        ValueKind::Number | ValueKind::Enum(_) | ValueKind::Boolean => tok
            .split(',')
            .filter(|t| !t.is_empty())
            .map(|t| coerce_kind(element, t, flag))
            .collect(),
        ValueKind::Array { .. } | ValueKind::Json => match parse_json(tok, flag)? {
            Value::Array(a) => Ok(a),
            v => Ok(vec![v]),
        },
    }
}

fn coerce(field: &FieldInfo, raw: &str, flag: &str) -> Result<Value, CaptainError> {
    if field.nullable && raw == "null" {
        return Ok(Value::Null);
    }
    if is_wait_condition(&field.base) {
        return wait_condition(raw);
    }
    coerce_kind(&field.value, raw, flag)
}

fn coerce_kind(v: &ValueKind, raw: &str, flag: &str) -> Result<Value, CaptainError> {
    match v {
        ValueKind::String | ValueKind::Enum(_) => Ok(Value::String(raw.to_owned())),
        ValueKind::Number => parse_number(raw)
            .ok_or_else(|| usage(format!("{flag} expects a number, got \"{raw}\""))),
        ValueKind::Boolean => parse_bool(raw, flag).map(Value::Bool),
        ValueKind::Array { .. } | ValueKind::Json => parse_json(raw, flag),
    }
}

/// JS `Number(raw)` for the forms people type: integers stay integers on the wire.
fn parse_number(raw: &str) -> Option<Value> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(i) = t.parse::<i64>() {
        return Some(json!(i));
    }
    let f = t.parse::<f64>().ok().filter(|f| f.is_finite())?;
    // 3.0 from "3.0" is still the integer 3, as in JS.
    #[allow(clippy::cast_possible_truncation, clippy::float_cmp)]
    if f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0 {
        return Some(json!(f as i64));
    }
    serde_json::Number::from_f64(f).map(Value::Number)
}

fn parse_bool(raw: &str, flag: &str) -> Result<bool, CaptainError> {
    match raw {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" => Ok(false),
        _ => Err(usage(format!(
            "{flag} expects true or false, got \"{raw}\""
        ))),
    }
}

fn parse_json(raw: &str, flag: &str) -> Result<Value, CaptainError> {
    serde_json::from_str(raw).map_err(|_| {
        usage(format!("{flag} expects JSON"))
            .with_hint(format!("e.g. {flag} '{{\"key\":\"value\"}}'"))
    })
}

fn parse_json_params(raw: &str) -> Result<Map<String, Value>, CaptainError> {
    match parse_json(raw, "--params")? {
        Value::Object(m) => Ok(m),
        _ => Err(usage("--params expects a JSON object")),
    }
}

/// `90s`, `5m`, `250ms`, `1h`; a bare number is milliseconds.
pub fn parse_duration(raw: &str, flag: &str) -> Result<u64, CaptainError> {
    let bad = || {
        usage(format!(
            "{flag} expects a duration like 90s, 5m or 250ms, got \"{raw}\""
        ))
    };
    let t = raw.trim();
    let split = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(t.len());
    let (num, unit) = t.split_at(split);
    let unit_ms = match unit {
        "" | "ms" => 1.0,
        "s" => 1000.0,
        "m" => 60_000.0,
        "h" => 3_600_000.0,
        _ => return Err(bad()),
    };
    if num.is_empty() || num.starts_with('.') || num.ends_with('.') || num.matches('.').count() > 1
    {
        return Err(bad());
    }
    let n: f64 = num.parse().map_err(|_| bad())?;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok((n * unit_ms).round() as u64)
}

fn get_in<'a>(obj: &'a Map<String, Value>, path: &[String]) -> Option<&'a Value> {
    let (head, tail) = path.split_first()?;
    let v = obj.get(head)?;
    if tail.is_empty() {
        Some(v)
    } else {
        get_in(v.as_object()?, tail)
    }
}

fn set_in(obj: &mut Map<String, Value>, path: &[String], value: Value) {
    let Some((head, tail)) = path.split_first() else {
        return;
    };
    if tail.is_empty() {
        // `--patch '{}' --repo x` and `--repo x --patch '{}'` mean the same: a JSON object flag
        // merges with the nested flags given before it instead of dropping them (Mac mini 12/16).
        match (obj.get_mut(head), value) {
            (Some(Value::Object(prev)), Value::Object(new)) => prev.extend(new),
            (_, v) => {
                obj.insert(head.clone(), v);
            }
        }
        return;
    }
    let child = obj
        .entry(head.clone())
        .or_insert_with(|| Value::Object(Map::new()));
    if !child.is_object() {
        *child = Value::Object(Map::new());
    }
    if let Value::Object(m) = child {
        set_in(m, tail, value);
    }
}

fn unknown_flag(cmd: &Command, spec: &CommandSpec, name: &str) -> CaptainError {
    let wanted = name.trim_start_matches("--");
    let close: Vec<&str> = spec
        .flags
        .iter()
        .map(|f| f.name.as_str())
        .filter(|n| distance(n, wanted) <= 2 || n.contains(wanted) || wanted.contains(n))
        .collect();
    let hint = if close.is_empty() {
        let all: Vec<String> = spec.flags.iter().map(|f| format!("--{}", f.name)).collect();
        format!(
            "{} accepts: {}",
            cmd.method,
            if all.is_empty() {
                "no flags".to_owned()
            } else {
                all.join(" ")
            }
        )
    } else {
        format!(
            "did you mean {}?",
            close
                .iter()
                .map(|n| format!("--{n}"))
                .collect::<Vec<_>>()
                .join(" or ")
        )
    };
    usage(format!("unknown option {name}")).with_hint(hint)
}

fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut d: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut prev = d[0];
        d[0] = i;
        for j in 1..=b.len() {
            let tmp = d[j];
            d[j] = (d[j] + 1)
                .min(d[j - 1] + 1)
                .min(prev + usize::from(a[i - 1] != b[j - 1]));
            prev = tmp;
        }
    }
    d[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::CommandTable;

    struct NoFiles;
    impl Files for NoFiles {
        fn read_file(&self, path: &str) -> std::io::Result<String> {
            Ok(format!("file:{path}"))
        }
        fn read_stdin(&self) -> std::io::Result<String> {
            Ok("stdin".into())
        }
    }

    fn parse(line: &str) -> Result<Value, CaptainError> {
        let words: Vec<String> = line.split(' ').map(str::to_owned).collect();
        let (g, rest) = extract_globals(&words, false)?;
        let t = CommandTable::build(Api::get()?)?;
        let hit = t.matches(&rest).ok_or_else(|| usage("no command"))?;
        parse_params(hit.command, &hit.rest, &g, &NoFiles)
    }

    #[test]
    fn positional_nested_and_numbers() {
        assert_eq!(
            parse("task set t_1 --intent verify --expect-version 3").unwrap(),
            json!({"patch": {"intent": "verify"}, "expectVersion": 3, "id": "t_1"})
        );
        assert_eq!(
            parse("task new Title --parent t_9 --brief-file b.md").unwrap(),
            json!({"parentId": "t_9", "brief": "file:b.md", "title": "Title"})
        );
    }

    #[test]
    fn a_param_given_twice_differently_is_refused() {
        let e = parse("comment add t_root --task-id t_child --field node --body hi").unwrap_err();
        assert!(e.to_string().contains("given twice"), "{e}");
        // The same value twice is harmless.
        assert!(parse("comment add t_root --task-id t_root --field node --body hi").is_ok());
        assert!(parse("task new T --brief a --brief b").is_err());
        let both = parse("task new T --acceptance a --acceptance b").unwrap();
        assert_eq!(both["acceptance"], "a\nb");
    }

    #[test]
    fn wait_shorthand_and_durations() {
        assert_eq!(
            parse("wait --any r_42ab:idle,exited a_13ef:answered --timeout 90s").unwrap(),
            json!({"any": [
                {"kind": "run", "id": "r_42ab", "states": ["idle", "exited"]},
                {"kind": "ask", "id": "a_13ef", "states": ["answered"]}
            ], "timeoutMs": 90000})
        );
        // Trials (M5): `capi wait --any tr_4c1d:done`.
        assert_eq!(
            wait_condition("tr_4c1d:done,stopped").unwrap(),
            json!({"kind": "trial", "id": "tr_4c1d", "states": ["done", "stopped"]})
        );
        assert!(wait_condition("x_1:done").is_err());
        assert_eq!(
            parse("wait --any tr_4c1d:done").unwrap(),
            json!({"any": [{"kind": "trial", "id": "tr_4c1d", "states": ["done"]}]})
        );
        // §21.3: `--variants` is an array; one comma-joined item is fine, the daemon splits it.
        let v =
            parse("trial start t_9c1d --variants opus:high,sonnet:medium --budget-usd 6").unwrap();
        assert_eq!(v["taskId"], json!("t_9c1d"));
        assert_eq!(v["budgetUsd"], json!(6));
        let vs: Vec<String> = v["variants"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .flat_map(|x| x.split(',').map(str::to_owned).collect::<Vec<_>>())
            .collect();
        assert_eq!(vs, ["opus:high", "sonnet:medium"]);
        assert_eq!(parse_duration("250ms", "-").unwrap(), 250);
        assert_eq!(parse_duration("1.5s", "-").unwrap(), 1500);
        assert!(parse_duration("5 minutes", "-").is_err());
    }

    #[test]
    fn unknown_flags_and_extra_words_are_usage_errors() {
        let e = parse("task set t_1 --bogus 1").unwrap_err();
        assert_eq!(e.code(), ErrorCode::Usage);
        let e = parse("task get a b").unwrap_err();
        assert!(e.body.message.contains("unexpected argument"));
        let e = parse("task set t_1 --intnt done").unwrap_err();
        assert!(e.body.hint.unwrap().contains("--intent"));
    }

    #[test]
    fn json_object_flag_merges_with_nested_flags() {
        assert_eq!(
            parse("task set t_1 --title A --patch {\"brief\":\"b\"}").unwrap(),
            json!({"patch": {"title": "A", "brief": "b"}, "id": "t_1"})
        );
    }

    #[test]
    fn globals_anywhere() {
        let words: Vec<String> = "--json task tree --fields a,b --yes"
            .split(' ')
            .map(str::to_owned)
            .collect();
        let (g, rest) = extract_globals(&words, false).unwrap();
        assert!(g.json && g.yes);
        assert_eq!(g.fields.unwrap(), vec!["a", "b"]);
        assert_eq!(rest, vec!["task", "tree"]);
    }
}
