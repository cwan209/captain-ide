//! `capi task open <task> [--file <path>] [--line <n>] [--print]`: a task's code in the person's
//! editor or IDE (Luke 12/21). The daemon says where the code is (`code.dir`); the editor is chosen
//! here (`captain_client::editor`: `CAPTAIN_EDITOR`, config.json `editor`, auto-detect, `open`).
//! `--print` only prints the directory and the command, e.g. for an agent or a script.

use std::fmt::Write as _;

use captain_client::editor::{self, Editor, Target};
use captain_client::{CallOptions, Env};
use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;
use serde_json::json;

use crate::app::{Ctx, connect};
use crate::args::{GlobalOpts, usage};

pub const USAGE: &str = "capi task open <task> [--file <path>] [--line <n>] [--print]";

#[derive(Debug, Default, PartialEq, Eq)]
struct Opts {
    task: String,
    file: Option<String>,
    line: Option<u32>,
    print: bool,
}

fn parse(args: &[String]) -> Result<Opts, CaptainError> {
    let mut o = Opts::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let (flag, inline) = a
            .split_once('=')
            .filter(|_| a.starts_with("--"))
            .map_or((a.as_str(), None), |(f, v)| (f, Some(v.to_owned())));
        let mut value = |name: &str| {
            inline
                .clone()
                .or_else(|| it.next().cloned())
                .ok_or_else(|| usage(format!("{name} needs a value\nusage: {USAGE}")))
        };
        match flag {
            "--print" => o.print = true,
            "--file" => o.file = Some(value("--file")?),
            "--line" => {
                let v = value("--line")?;
                o.line = Some(
                    v.parse()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or_else(|| usage(format!("--line wants a line number, got {v}")))?,
                );
            }
            f if f.starts_with('-') => {
                return Err(usage(format!("unknown option {f}\nusage: {USAGE}")));
            }
            _ if o.task.is_empty() => o.task.clone_from(a),
            _ => return Err(usage(format!("one task only\nusage: {USAGE}"))),
        }
    }
    if o.task.is_empty() {
        return Err(usage(format!("which task?\nusage: {USAGE}")));
    }
    if o.line.is_some() && o.file.is_none() {
        return Err(usage("--line goes with --file"));
    }
    // The file is joined to the task's directory: keep it inside (Mac mini 12/21 passed
    // ../../../etc/passwd straight to the editor).
    if let Some(f) = &o.file {
        let p = std::path::Path::new(f);
        if p.is_absolute()
            || p.components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(usage(format!(
                "--file is a path inside the task's folder, got {f}"
            )));
        }
    }
    Ok(o)
}

/// `code.dir`'s answer.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Dir {
    path: String,
    note: Option<String>,
}

pub fn run(args: &[String], ctx: &mut Ctx<'_>, _g: &GlobalOpts) -> Result<i32, CaptainError> {
    let o = parse(args)?;
    let conn = connect(&ctx.env)?;
    let got = conn.call(
        "code.dir",
        &json!({"taskId": o.task}),
        &CallOptions::default(),
    )?;
    let dir: Dir = serde_json::from_value(got)
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("code.dir: {e}")))?;
    let target = Target {
        dir: dir.path.clone().into(),
        file: o.file.clone(),
        line: o.line,
    };
    let lines = report(&ctx.env, &dir, &target, o.print)?;
    ctx.out
        .write_all(lines.as_bytes())
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("stdout: {e}")))?;
    Ok(0)
}

/// Opens (unless `print`) and says what happened, one fact per line.
fn report(env: &Env, dir: &Dir, t: &Target, print: bool) -> Result<String, CaptainError> {
    let mut out = format!("{}\n", dir.path);
    if let Some(note) = &dir.note {
        let _ = writeln!(out, "note: {note}");
    }
    let Some(ed) = editor::for_env(env) else {
        out.push_str("no editor found: set \"editor\" in config.json (e.g. \"code\", \"cursor\", \"zed\", \"idea\") or CAPTAIN_EDITOR\n");
        return Ok(out);
    };
    let lost = t.line.is_some() && !ed.jumps_to_line();
    if print {
        let _ = writeln!(out, "command: {}", command_line(&ed, t));
        if lost {
            let _ = writeln!(out, "note: {} can't jump to a line", ed.label);
        }
        return Ok(out);
    }
    ed.launch(t).map_err(|e| {
        CaptainError::new(
            ErrorCode::Internal,
            format!("could not start {}: {e}", ed.program.display()),
        )
        .with_hint("set \"editor\" in config.json to a command that exists, or use --print")
    })?;
    if ed.label == "open" {
        out.push_str("opened with the system default app (Finder for a folder)");
    } else {
        let _ = write!(out, "opened in {}", ed.label);
    }
    if ed.detected {
        out.push_str(" (found on this Mac; set \"editor\" in config.json to choose)");
    }
    if lost {
        let _ = write!(out, "; {} can't jump to a line", ed.label);
    }
    out.push('\n');
    Ok(out)
}

/// For `--print`: the command as one line, arguments with spaces quoted.
fn command_line(ed: &Editor, t: &Target) -> String {
    std::iter::once(ed.program.to_string_lossy().into_owned())
        .chain(ed.args(t))
        .map(|a| if a.contains(' ') { format!("'{a}'") } else { a })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn parses_task_file_line_and_print() {
        assert_eq!(
            parse(&w("t_1 --file src/a.rs --line=12 --print")).unwrap(),
            Opts {
                task: "t_1".into(),
                file: Some("src/a.rs".into()),
                line: Some(12),
                print: true,
            }
        );
        for bad in [
            "",
            "--print",
            "t_1 t_2",
            "t_1 --line 3",
            "t_1 --file a --line 0",
            "t_1 --x",
            "t_1 --file ../../etc/passwd",
            "t_1 --file /etc/passwd",
        ] {
            let args: Vec<String> = bad
                .split(' ')
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            assert_eq!(parse(&args).unwrap_err().code(), ErrorCode::Usage, "{bad}");
        }
    }

    #[test]
    fn print_names_the_dir_the_note_and_the_command() {
        let env = Env::from_pairs([
            ("CAPTAIN_EDITOR", "/x/my editor/code"),
            ("HOME", "/nonexistent"),
        ]);
        let dir = Dir {
            path: "/w/t_1".into(),
            note: Some("it has not run yet".into()),
        };
        let t = Target {
            dir: "/w/t_1".into(),
            file: Some("a.rs".into()),
            line: Some(3),
        };
        assert_eq!(
            report(&env, &dir, &t, true).unwrap(),
            "/w/t_1\nnote: it has not run yet\ncommand: '/x/my editor/code' /w/t_1 -g /w/t_1/a.rs:3\n"
        );
    }

    #[test]
    fn a_missing_editor_is_an_error_with_a_hint() {
        let env = Env::from_pairs([
            ("CAPTAIN_EDITOR", "/definitely/not/here"),
            ("HOME", "/nonexistent"),
        ]);
        let dir = Dir {
            path: "/w".into(),
            note: None,
        };
        let t = Target {
            dir: "/w".into(),
            file: None,
            line: None,
        };
        assert!(
            report(&env, &dir, &t, false)
                .unwrap_err()
                .body
                .hint
                .is_some()
        );
    }

    #[test]
    fn launching_says_which_editor() {
        let env = Env::from_pairs([
            ("CAPTAIN_EDITOR", "true"),
            ("PATH", "/usr/bin:/bin"),
            ("HOME", "/nonexistent"),
        ]);
        let dir = Dir {
            path: "/w".into(),
            note: None,
        };
        let t = Target {
            dir: "/w".into(),
            file: Some("a".into()),
            line: Some(2),
        };
        assert_eq!(
            report(&env, &dir, &t, false).unwrap(),
            "/w\nopened in true; true can't jump to a line\n"
        );
    }
}
