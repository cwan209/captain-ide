//! `capi` entry: global flags, help, generated method commands, and the hand-written local commands.
//! The black-box suite holds its behaviour and exit codes.

use std::io::Write;

use captain_client::{CallOptions, ClientOptions, Connection, Env};
use captain_protocol::{Api, CaptainError, ErrorCode};
use serde_json::Value;

use crate::args::{Files, GlobalOpts, extract_globals, parse_params, usage};
use crate::commands::{Command, CommandTable};
use crate::help::{LocalCommandInfo, command_help, help_index, help_text, schema_of, starts_with};
use crate::invalid::{did_you_mean, validate_params};
use crate::local::LOCAL_COMMANDS;
use crate::meta::TEST_ONLY_METHODS;
use crate::output::{
    check_fields, exit_code_for_result, next_step, print_error, print_result, printable,
};
use crate::steps::instead_of;

/// Everything a run of `capi` touches. Tests pass buffers and a fake environment.
pub struct Ctx<'a> {
    pub env: Env,
    pub out: &'a mut dyn Write,
    pub err: &'a mut dyn Write,
    pub files: &'a dyn Files,
}

impl std::fmt::Debug for Ctx<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ctx")
            .field("env", &self.env)
            .finish_non_exhaustive()
    }
}

const BUILTIN: &[LocalCommandInfo] = &[
    LocalCommandInfo {
        path: &["help"],
        summary: "List commands (--json: with methods and permissions).",
        usage: "capi help [noun] [--json]",
    },
    LocalCommandInfo {
        path: &["version"],
        summary: "The release and build of this program.",
        usage: "capi --version [--json]",
    },
    LocalCommandInfo {
        path: &["schema"],
        summary: "JSON Schema of the method table, or of one noun or method.",
        usage: "capi schema [noun|method] --json",
    },
    LocalCommandInfo {
        path: &["call"],
        summary: "Call any method directly with JSON params.",
        usage: "capi call <method> --params '<json>'",
    },
];

/// Returns the exit code (§10.3); never panics on bad input.
pub fn main(argv: &[String], ctx: &mut Ctx<'_>) -> i32 {
    let json_env = ctx.env.get("CAP_OUTPUT") == Some("json");
    let (globals, words) = match extract_globals(argv, json_env) {
        Ok(x) => x,
        Err(e) => {
            print_error(ctx.out, ctx.err, &e, json_env);
            return e.exit_code();
        }
    };
    let words = eval_is_trial(&words).unwrap_or(words);
    let done = removed_command(&words).map_or_else(|| run(ctx, &globals, &words), Err);
    match done {
        Ok(code) => code,
        Err(e) => {
            print_error(ctx.out, ctx.err, &e, globals.json);
            e.exit_code()
        }
    }
}

fn local_infos() -> Vec<LocalCommandInfo> {
    BUILTIN
        .iter()
        .cloned()
        .chain(LOCAL_COMMANDS.iter().map(|l| LocalCommandInfo {
            path: l.path,
            summary: l.summary,
            usage: l.usage,
        }))
        .collect()
}

/// `capi eval …` is `capi trial …` (Luke 12/21: people call them evals; the protocol keeps
/// `trial.*`). Also `capi help eval`.
fn eval_is_trial(words: &[String]) -> Option<Vec<String>> {
    let at = match words.first().map(String::as_str) {
        Some("eval") => 0,
        Some("help") if words.get(1).map(String::as_str) == Some("eval") => 1,
        _ => return None,
    };
    let mut w = words.to_vec();
    "trial".clone_into(&mut w[at]);
    Some(w)
}

/// `capi tui` and `capi open` say where the terminal UI and the browser UI went: without this a
/// person who still types it gets "unknown command" and a guess at a similar one.
fn removed_command(words: &[String]) -> Option<CaptainError> {
    if words.first().map(String::as_str) == Some("open") {
        let gone = usage("capi open was removed: Quoll has no browser UI any more");
        return Some(gone.with_hint("open Quoll.app; `capi help` lists the commands"));
    }
    (words.first().map(String::as_str) == Some("tui")).then(|| {
        usage("capi tui was removed: Quoll has no terminal UI any more").with_hint(
            "open Quoll.app; `capi help` lists the commands, `capi run attach <run>` puts an agent's terminal in this one",
        )
    })
}

enum Target<'a> {
    Known(&'a Command, Vec<String>),
    /// A test build's method that the snapshot leaves out (`capi call system.clockAdvance`).
    TestOnly(String, Vec<String>),
}

fn run(ctx: &mut Ctx<'_>, globals: &GlobalOpts, words: &[String]) -> Result<i32, CaptainError> {
    let api = Api::get()?;
    let table = CommandTable::build(api)?;
    let first = words.first().map(String::as_str);

    if first.is_none() || first == Some("help") {
        return help(ctx, &table, globals, words.get(1..).unwrap_or_default());
    }
    if crate::version::asked(first) {
        crate::version::print(ctx, globals.json);
        return Ok(0);
    }
    if first == Some("schema") {
        let schema = schema_of(api, words.get(1).map(String::as_str))?;
        print_result(ctx.out, &schema, true, None);
        return Ok(0);
    }
    if let Some(l) = LOCAL_COMMANDS.iter().find(|l| {
        l.path
            .iter()
            .enumerate()
            .all(|(i, p)| words.get(i).map(String::as_str) == Some(*p))
    }) {
        // Before running: `capi daemon install --help` used to install the LaunchAgent (12/15).
        if globals.help {
            let _ = writeln!(ctx.out, "{}\n\nUsage: {}", l.summary, l.usage);
            return Ok(0);
        }
        return (l.run)(&words[l.path.len()..], ctx, globals);
    }

    let commands = table.commands.clone();
    let target = if first == Some("call") {
        let name = words.get(1).map_or("(none)", String::as_str);
        let rest = words.get(2..).unwrap_or_default().to_vec();
        if let Some(c) = commands.iter().find(|c| c.method == name) {
            Target::Known(c, rest)
        } else if api.method(name).is_ok() {
            // Hidden plumbing (run.signal …) is still callable by name.
            let hidden = Command {
                path: api.cli_path(name)?,
                method: name.to_owned(),
                spec: api.method(name)?,
            };
            return call_method(ctx, globals, &hidden, &rest);
        } else if TEST_ONLY_METHODS.contains(&name) {
            Target::TestOnly(name.to_owned(), rest)
        } else {
            return Err(usage(format!("unknown method {name}"))
                .with_hint("list methods with `capi schema --json`"));
        }
    } else {
        let exact = table.matches(words);
        let guessed = if exact.is_none() {
            table.guess(words)
        } else {
            None
        };
        if let Some(g) = &guessed {
            // On stderr: a --json caller's stdout stays one envelope, and the agent learns the real
            // name. The argument order too: `addDep b a` read as "b depends on a" was recorded
            // backwards (Mac mini 12/17), so the note spells out what each position meant.
            let pos: Vec<String> = g
                .command
                .spec
                .cli
                .positional
                .iter()
                .map(|k| format!("<{k}>"))
                .collect();
            let mut real = g.command.path.clone();
            real.extend(pos);
            let _ = writeln!(
                ctx.err,
                "note: `capi {}` is `capi {}`; ran that.",
                words.iter().take(2).cloned().collect::<Vec<_>>().join(" "),
                real.join(" ").trim()
            );
        }
        let Some(hit) = exact.or(guessed) else {
            return unknown_command(ctx, &table, globals, words);
        };
        if globals.help {
            let _ = writeln!(ctx.out, "{}", command_help(hit.command)?);
            return Ok(0);
        }
        Target::Known(hit.command, hit.rest)
    };

    match target {
        Target::Known(cmd, rest) => call_method(ctx, globals, cmd, &rest),
        Target::TestOnly(name, rest) => {
            if !rest.is_empty() {
                return Err(usage("test-only methods take --params only"));
            }
            let params: Value = match &globals.params {
                Some(p) => {
                    serde_json::from_str(p).map_err(|_| usage("--params expects a JSON object"))?
                }
                None => Value::Object(serde_json::Map::new()),
            };
            let conn = connect(&ctx.env)?;
            let result = conn.call(&name, &params, &CallOptions::default())?;
            print_result(ctx.out, &result, globals.json, globals.fields.as_deref());
            Ok(0)
        }
    }
}

fn help(
    ctx: &mut Ctx<'_>,
    table: &CommandTable,
    globals: &GlobalOpts,
    words: &[String],
) -> Result<i32, CaptainError> {
    let local = local_infos();
    if !words.is_empty()
        && table.under(words).is_empty()
        && !local.iter().any(|l| starts_with(l.path, words))
    {
        return unknown_command(ctx, table, globals, words);
    }
    // One command: the same page as `--help`, which has its options.
    let one = table.matches(words).filter(|h| h.rest.is_empty());
    if globals.json {
        print_result(ctx.out, &help_index(table, &local), true, None);
    } else if let Some(hit) = one {
        let _ = writeln!(ctx.out, "{}", command_help(hit.command)?);
    } else {
        let _ = writeln!(ctx.out, "{}", help_text(table, &local, words));
    }
    Ok(0)
}

fn unknown_command(
    ctx: &mut Ctx<'_>,
    table: &CommandTable,
    globals: &GlobalOpts,
    words: &[String],
) -> Result<i32, CaptainError> {
    let near = table.under(&words[..1]);
    if !near.is_empty() && globals.help {
        let _ = writeln!(ctx.out, "{}", help_text(table, &local_infos(), &words[..1]));
        return Ok(0);
    }
    let shown: Vec<&str> = words
        .iter()
        .filter(|w| !w.starts_with('-'))
        .take(2)
        .map(String::as_str)
        .collect();
    let list = if near.is_empty() {
        "run `capi help` for the list of commands".to_owned()
    } else {
        format!(
            "{} commands: {}",
            words[0],
            near.iter()
                .map(|c| c.path[1..].join(" "))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let what = match shown.as_slice() {
        [] if words[0].starts_with('-') => format!("unknown option {}", words[0]),
        [_] if !near.is_empty() => format!("which {} command?", words[0]),
        _ => format!("unknown command: capi {}", shown.join(" ")),
    };
    let local: Vec<&[&str]> = LOCAL_COMMANDS.iter().map(|l| l.path).collect();
    let hint = did_you_mean(table, &local, words).map_or_else(
        || list.clone(),
        |c| format!("did you mean `capi {c}`? {list}"),
    );
    Err(usage(what).with_hint(hint))
}

/// A dry run or a key that the command would not keep is refused, never passed over.
fn check_promises(cmd: &Command, globals: &GlobalOpts) -> Result<(), CaptainError> {
    if globals.dry_run && !cmd.spec.mutates {
        return Err(usage(format!(
            "--dry-run applies only to commands that change state; {} does not",
            cmd.method
        )));
    }
    if globals.idempotency_key.is_some() && !cmd.spec.mutates {
        return Err(usage(
            "--idempotency-key applies only to commands that change state",
        ));
    }
    if globals.idempotency_key.is_some()
        && !captain_protocol::api::takes_idempotency_key(&cmd.method)
    {
        return Err(CaptainError::new(
            ErrorCode::Validation,
            format!(
                "{} takes no --idempotency-key: a repeat does it again",
                cmd.method
            ),
        )
        .with_hint("run it without the key; before a repeat, look whether the first one worked"));
    }
    if globals.dry_run && !captain_protocol::api::has_dry_run(&cmd.method) {
        // Same code the daemon would answer with; refused here so the message can say what to do.
        return Err(CaptainError::new(
            ErrorCode::Validation,
            format!("{} has no dry run; run it without --dry-run", cmd.method),
        ));
    }
    Ok(())
}

pub fn connect(env: &Env) -> Result<Connection, CaptainError> {
    Connection::connect(&ClientOptions::from_env(env)?.patient())
}

fn call_method(
    ctx: &mut Ctx<'_>,
    globals: &GlobalOpts,
    cmd: &Command,
    rest: &[String],
) -> Result<i32, CaptainError> {
    // `capi wiki edit <page>` and nothing else: edit the body in $EDITOR (§9.5).
    if cmd.method == "wiki.edit" && rest.len() == 1 && !rest[0].starts_with('-') && !globals.json {
        if let Some(r) = crate::wiki::edit_in_editor(&ctx.env, &connect(&ctx.env)?, &rest[0])? {
            print_result(ctx.out, &r, false, None);
        } else {
            let _ = ctx.err.write_all(b"no change; nothing saved\n");
        }
        return Ok(0);
    }
    let api = Api::get()?;
    let cmd = &instead_of(api, cmd, rest, globals)?;
    let mut params = parse_params(cmd, rest, globals, ctx.files)?;
    if matches!(cmd.method.as_str(), "task.report" | "task.improve") && params["lang"].is_null() {
        // The protocol's own default is Chinese.
        params["lang"] = "en".into();
    }
    if cmd.method == "source.pr"
        && let Some(n) = params["pr"].as_str().map(str::trim)
        && let bare = n.trim_start_matches('#')
        && !bare.is_empty()
        && bare.bytes().all(|b| b.is_ascii_digit())
    {
        // `source pr 7`: the protocol wants three characters at least.
        params["pr"] = format!("pr#{bare}").into();
    }
    validate_params(api, cmd, &params)?;
    if let Some(note) = check_fields(cmd, globals.fields.as_deref().unwrap_or_default())? {
        let _ = writeln!(ctx.err, "{note}");
    }

    check_promises(cmd, globals)?;
    let previewable = captain_protocol::api::has_dry_run(&cmd.method);
    if cmd.spec.destructive && !globals.yes && !globals.dry_run {
        return Err(CaptainError::new(
            ErrorCode::ConfirmRequired,
            format!("{} is destructive and needs --yes", cmd.method),
        )
        .with_hint(if previewable {
            "preview with --dry-run first, then repeat with --yes"
        } else {
            "repeat with --yes"
        }));
    }
    let opts = CallOptions {
        dry_run: globals.dry_run,
        idempotency_key: globals.idempotency_key.clone(),
        confirmed: cmd.spec.destructive && globals.yes,
    };
    let conn = connect(&ctx.env)?;
    if !globals.yes && !globals.dry_run {
        crate::ends_tree::ask_first(&conn, &cmd.method, &params)?;
    }
    let mut result = conn.call(&cmd.method, &params, &opts)?;
    if !globals.json {
        printable(&mut result);
    }
    if cmd.method == "task.report"
        && !globals.json
        && globals.fields.is_none()
        && let Ok(r) = crate::report::Report::parse(&result)
    {
        let lang = crate::report::Lang::parse(params["lang"].as_str());
        let _ = writeln!(ctx.out, "{}", report_text(&ctx.env, &r, lang));
    } else if let (false, None, Some(text)) = (
        globals.json,
        &globals.fields,
        crate::wiki::render(&cmd.method, &result)
            .or_else(|| crate::result::render(&cmd.method, &result))
            .or_else(|| crate::steps::render(&cmd.method, &result))
            .or_else(|| crate::improve::render(&cmd.method, &result))
            .or_else(|| {
                let person = std::io::IsTerminal::is_terminal(&std::io::stdout());
                person.then(|| {
                    crate::tree::render(&cmd.method, &result)
                        .or_else(|| crate::lists::render(&cmd.method, &result))
                })?
            }),
    ) {
        let _ = writeln!(ctx.out, "{text}");
    } else {
        print_result(ctx.out, &result, globals.json, globals.fields.as_deref());
    }
    if globals.dry_run && !globals.json {
        // A preview prints the would-be record, ids included; say so, or it reads as created (#259).
        let _ = ctx
            .err
            .write_all(b"dry run: nothing was changed; repeat without --dry-run to do it\n");
    }
    if !globals.dry_run
        && (cmd.method != "task.create" || !globals.json)
        && let Some(next) = next_step(&cmd.method, &params, &result)
    {
        let _ = ctx.err.write_all(next.as_bytes());
    }
    Ok(exit_code_for_result(&result))
}

/// `capi task report` for a person: the timeline as text, coloured only on a terminal that wants it.
fn report_text(env: &Env, r: &crate::report::Report, lang: crate::report::Lang) -> String {
    use std::io::IsTerminal;
    let tty = std::io::stdout().is_terminal();
    let cols = env
        .get("COLUMNS")
        .and_then(|c| c.parse::<usize>().ok())
        .or_else(|| {
            tty.then(crossterm::terminal::size)
                .and_then(Result::ok)
                .map(|(w, _)| usize::from(w))
        })
        .unwrap_or(100);
    let color = tty && env.get("NO_COLOR").is_none();
    let lines = crate::report::render(r, lang, cols, color);
    if color {
        crate::report::ansi(&lines)
    } else {
        crate::report::plain(&lines)
    }
}

#[cfg(test)]
mod tests {
    use super::{eval_is_trial, removed_command};

    fn w(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn a_removed_command_says_what_to_use() {
        let e = removed_command(&w("tui")).map(|e| e.body);
        assert!(
            e.is_some_and(|b| b.message.contains("removed")
                && b.hint.is_some_and(|h| h.contains("Quoll.app")))
        );
        let open = removed_command(&w("open --print")).map(|e| e.body);
        assert!(open.is_some_and(|b| b.message.contains("no browser UI")));
        assert!(removed_command(&w("task open t_1")).is_none());
        assert!(removed_command(&w("task list")).is_none());
    }

    #[test]
    fn eval_is_the_trial_command() {
        assert_eq!(
            eval_is_trial(&w("eval show tr_1")),
            Some(w("trial show tr_1"))
        );
        assert_eq!(eval_is_trial(&w("help eval")), Some(w("help trial")));
        assert_eq!(eval_is_trial(&w("task show eval")), None);
    }
}
