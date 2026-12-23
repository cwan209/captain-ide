//! What `capi` says when a command's input does not fit: in the words of the command line, `<title>`
//! and `--expect-version`, not the protocol's `title` and `expectVersion`.

use captain_protocol::{Api, CaptainError, ErrorCode};
use serde_json::{Value, json};

use crate::args::{CommandSpec, command_spec, distance};
use crate::commands::{Command, CommandTable};
use crate::meant::meant;

/// Validate shaped params against the method's schema; field errors exit 7 (§10.3).
pub fn validate_params(api: &Api, cmd: &Command, params: &Value) -> Result<(), CaptainError> {
    let Err(e) = api.check_params(&cmd.method, params) else {
        return Ok(());
    };
    let spec = command_spec(cmd)?;
    // `print_error` puts `capi: ` in front.
    let command = cmd.path.join(" ");
    let mut missing = Vec::new();
    let mut wrong = Vec::new();
    for i in e
        .body
        .data
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let text = |k: &str| i.get(k).and_then(Value::as_str).unwrap_or_default();
        let path = text("path").trim_start_matches('/').replace('/', ".");
        match missing_key(text("message")).filter(|_| path.is_empty()) {
            Some(key) => missing.push(key.to_owned()),
            None => wrong.push((
                text("message").replace("t_1a2b", id_example(cmd, &path)),
                path,
            )),
        }
    }
    let message = match (missing.as_slice(), wrong.first()) {
        ([], Some((said, path))) if path.is_empty() => format!("{command}: {said}"),
        ([], Some((said, path))) => format!("{command}: {}: {said}", word_for(&spec, path)),
        ([], None) => format!("invalid params for {}", cmd.method),
        ([one], _) => format!("{command} needs {}", word_for(&spec, one)),
        ([most @ .., last], _) => format!(
            "{command} needs {} and {}",
            most.iter()
                .map(|k| word_for(&spec, k))
                .collect::<Vec<_>>()
                .join(", "),
            word_for(&spec, last)
        ),
    };
    let help = format!("see `capi {command} --help`");
    let from = match cmd.method.as_str() {
        "wiki.edit" => "capi wiki show <page>",
        // A plan's text has a version of its own, 0 before the first.
        "plan.setProse" | "plan.setParts" => "capi plan show <id> --json",
        _ => "capi task get <id>",
    };
    let hint = if missing.iter().any(|k| k == "expectVersion") {
        format!("--expect-version is the `version` that `{from}` shows; {help}")
    } else {
        help
    };
    let issues: Vec<Value> = wrong
        .iter()
        .map(|(said, path)| json!({"path": path, "message": said}))
        .collect();
    Err(CaptainError::new(ErrorCode::Validation, message)
        .with_hint(hint)
        .with_data(json!({ "issues": issues })))
}

/// The param in `"title" is a required property`.
fn missing_key(message: &str) -> Option<&str> {
    message
        .strip_suffix("\" is a required property")?
        .strip_prefix('"')
}

/// How a person gives this param: `<title>` by its place, `--task-id` by name.
fn word_for(spec: &CommandSpec, path: &str) -> String {
    if spec.positional.iter().any(|(k, _)| k == path) {
        return format!("<{path}>");
    }
    // The object itself, which nobody types: each of its fields has an option.
    if path == "patch" {
        return "something to change (--title, --brief, --intent …)".to_owned();
    }
    spec.flags
        .iter()
        .find(|f| !f.file && !f.duration && f.target.join(".") == path)
        .map_or_else(|| path.to_owned(), |f| format!("--{}", f.name))
}

/// An id of the kind this param takes: `capi ask answer zzz` is not after a task's.
fn id_example(cmd: &Command, path: &str) -> &'static str {
    match (path, cmd.path.first().map(String::as_str)) {
        ("runId", _) | ("id", Some("run")) => "r_1a2b",
        ("threadId", _) => "ct_1a2b",
        ("trialId", _) | ("id", Some("trial")) => "tr_1a2b",
        ("id", Some("ask")) => "a_1a2b",
        ("id", Some("artifact")) => "af_1a2b",
        ("id", Some("token")) => "tk_1a2b",
        ("id", Some("watch")) => "sb_1a2b",
        _ => "t_1a2b",
    }
}

/// The command a typo or a half-remembered name was meant to be: `taks list`, `tasks`, `new`.
#[must_use]
pub fn did_you_mean(table: &CommandTable, local: &[&[&str]], words: &[String]) -> Option<String> {
    if let Some(c) = meant(words) {
        return Some(c.to_owned());
    }
    let first = words.first()?;
    // Most short words are two letters from another: `done` is no typo of `move`, nor `get` of `set`.
    let close = |a: &str, b: &str| {
        if a.len().min(b.len()) >= 5 {
            return a != b && distance(a, b) <= 2;
        }
        let letters = |w: &str| {
            let mut l: Vec<char> = w.chars().collect();
            l.sort_unstable();
            l
        };
        a != b
            && a.chars().next() == b.chars().next()
            && (distance(a, b) <= 1 || letters(a) == letters(b))
    };
    let known = |w: &[String]| table.matches(w).is_some() || table.guess(w).is_some();
    let firsts = table
        .commands
        .iter()
        .filter_map(|c| c.path.first().map(String::as_str))
        .chain(local.iter().filter_map(|p| p.first().copied()));
    // The verb of a noun that exists: `task lst`.
    if let Some(verb) = words.get(1)
        && let Some(c) = table
            .under(&words[..1])
            .into_iter()
            .find(|c| c.path.get(1).is_some_and(|v| close(v, verb)))
    {
        return Some(c.path.join(" "));
    }
    if table.under(&words[..1]).is_empty()
        && let Some(noun) = firsts
            .filter(|n| close(n, first))
            .min_by_key(|n| distance(n, first))
    {
        let mut fixed = vec![noun.to_owned()];
        fixed.extend(words.get(1).cloned());
        let whole = known(&fixed);
        // `capi tasks`: the list is what a bare plural asks for.
        if !whole && fixed.len() == 1 && known(&[noun.to_owned(), "list".to_owned()]) {
            fixed.push("list".to_owned());
        } else if !whole {
            fixed.truncate(1);
        }
        return Some(fixed.join(" "));
    }
    // A verb with its noun left out is about tasks: `capi new "…"`, `capi list`.
    let task = ["task".to_owned(), first.clone()];
    known(&task).then(|| task.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::{GlobalOpts, parse_params};

    struct NoFiles;
    impl crate::args::Files for NoFiles {
        fn read_file(&self, _: &str) -> std::io::Result<String> {
            Ok(String::new())
        }
        fn read_stdin(&self) -> std::io::Result<String> {
            Ok(String::new())
        }
    }

    fn w(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_owned).collect()
    }

    fn said(line: &str) -> (String, String) {
        let api = Api::get().unwrap();
        let t = CommandTable::build(api).unwrap();
        let words = w(line);
        let hit = t.matches(&words).unwrap();
        let p = parse_params(hit.command, &hit.rest, &GlobalOpts::default(), &NoFiles).unwrap();
        let e = validate_params(api, hit.command, &p).unwrap_err();
        (e.body.message, e.body.hint.unwrap())
    }

    #[test]
    fn what_is_missing_is_named_as_it_is_typed() {
        assert_eq!(said("task new").0, "task new needs <title>");
        let (m, hint) = said("plan approve");
        assert_eq!(m, "plan approve needs <id> and --expect-version");
        assert!(hint.contains("capi task get"), "{hint}");
        // Its own version, not the task's: that one would be refused as a conflict.
        let (_, hint) = said("plan prose t_1a2b --prose x");
        assert!(hint.contains("capi plan show"), "{hint}");
        let (m, _) = said("task set t_1a2b");
        assert!(m.ends_with("(--title, --brief, --intent …)"), "{m}");
        assert_eq!(
            said("artifact add").0,
            "artifact add needs --task-id, --kind and <ref>"
        );
    }

    #[test]
    fn a_wrong_value_names_its_option_and_the_right_kind_of_id() {
        let (m, _) = said("task set t_1a2b --intent nope --expect-version 1");
        assert!(m.starts_with("task set: --intent: \"nope\""), "{m}");
        let (m, _) = said("ask dismiss zzz");
        assert!(m.contains("<id>") && m.contains("a_1a2b"), "{m}");
    }

    #[test]
    fn typos_get_a_guess() {
        let t = CommandTable::build(Api::get().unwrap()).unwrap();
        let local: &[&[&str]] = &[&["doctor"], &["upgrade"]];
        let guess = |s: &str| did_you_mean(&t, local, &w(s));
        assert_eq!(guess("tasks").as_deref(), Some("task list"));
        assert_eq!(guess("taks list").as_deref(), Some("task list"));
        assert_eq!(guess("task delte").as_deref(), Some("task delete"));
        assert_eq!(guess("doctr").as_deref(), Some("doctor"));
        assert_eq!(guess("new x").as_deref(), Some("task new"));
        // Near in letters only, and `artifact set` would write.
        assert_eq!(guess("artifact got"), None);
        assert_eq!(guess("init"), None);
        assert_eq!(guess("frobnicate"), None);
        assert_eq!(guess("task"), None);
    }
}
