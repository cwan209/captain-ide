//! `capi task open <task> [--file <path>] [--line <n>] [--print]`: a task's code in the person's
//! editor or IDE (Luke 12/21). The daemon says where the code is (`code.dir`); the editor is chosen
//! here (`captain_client::editor`: `CAPTAIN_EDITOR`, config.json `editor`, auto-detect, `open`).
//! `--print` only prints the directory and the command, e.g. for an agent or a script; `--json`
//! says the same as one object.

use std::fmt::Write as _;

use captain_client::editor::{self, Editor, Target};
use captain_client::{CallOptions, Env};
use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;
use serde_json::json;

use crate::app::{Ctx, connect};
use crate::args::{GlobalOpts, usage};

pub const USAGE: &str = "capi task open <task> [--file <path>] [--line <n>] [--print] [--json]";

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
    // The daemon only says "invalid code.dir params" (Mac mini 12/21): name the mistake here.
    if !is_task_ref(&o.task) {
        return Err(usage(format!(
            "\"{}\" is not a task id: they look like t_1a2b3c4d (capi task list shows them)",
            o.task
        )));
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

/// `t_` and 4 to 32 hex digits: a full id, or the prefix or tail the daemon resolves.
fn is_task_ref(s: &str) -> bool {
    s.strip_prefix("t_").is_some_and(|h| {
        (4..=32).contains(&h.len()) && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// `code.dir`'s answer.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Dir {
    path: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    task_id: Option<String>,
    note: Option<String>,
}

pub fn run(args: &[String], ctx: &mut Ctx<'_>, g: &GlobalOpts) -> Result<i32, CaptainError> {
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
    let lines = if g.json {
        report_json(&ctx.env, &dir, &target, o.print)?
    } else {
        report(&ctx.env, &dir, &target, o.print)?
    };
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
    launch(&ed, t)?;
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

/// `--json`: what [`report`] says, as one object.
fn report_json(env: &Env, dir: &Dir, t: &Target, print: bool) -> Result<String, CaptainError> {
    let ed = editor::for_env(env);
    if let (Some(ed), false) = (&ed, print) {
        launch(ed, t)?;
    }
    let mut v = json!({
        "path": dir.path,
        "kind": dir.kind,
        "taskId": dir.task_id,
        "note": dir.note,
        "editor": ed.as_ref().map(|e| json!({
            "label": e.label,
            "program": e.program.to_string_lossy(),
            "detected": e.detected,
        })),
        "command": ed.as_ref().map(|e| {
            std::iter::once(e.program.to_string_lossy().into_owned())
                .chain(e.args(t))
                .collect::<Vec<_>>()
        }),
        "opened": ed.is_some() && !print,
        "lineDropped": t.line.is_some() && ed.as_ref().is_some_and(|e| !e.jumps_to_line()),
    });
    // The usual envelope. The same fields stay beside it: until v0.3.2 they were all there was, and
    // scripts read them there.
    let data = v.clone();
    if let Some(m) = v.as_object_mut() {
        m.insert("ok".into(), json!(true));
        m.insert("data".into(), data);
    }
    Ok(format!("{v}\n"))
}

fn launch(ed: &Editor, t: &Target) -> Result<(), CaptainError> {
    ed.launch(t).map_err(|e| {
        CaptainError::new(
            ErrorCode::Internal,
            format!("could not start {}: {e}", ed.program.display()),
        )
        .with_hint("set \"editor\" in config.json to a command that exists, or use --print")
    })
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
            parse(&w("t_1234 --file src/a.rs --line=12 --print")).unwrap(),
            Opts {
                task: "t_1234".into(),
                file: Some("src/a.rs".into()),
                line: Some(12),
                print: true,
            }
        );
        for bad in [
            "",
            "--print",
            "t_1234 t_5678",
            "abc",
            "t_xyz1",
            "t_12",
            "t_1234 --line 3",
            "t_1234 --file a --line 0",
            "t_1234 --x",
            "t_1234 --file ../../etc/passwd",
            "t_1234 --file /etc/passwd",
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
            kind: "worktree".into(),
            task_id: Some("t_1".into()),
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
            kind: "repo".into(),
            task_id: None,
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
            kind: "repo".into(),
            task_id: None,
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

    #[test]
    fn json_print_is_one_object() {
        let env = Env::from_pairs([("CAPTAIN_EDITOR", "/x/code"), ("HOME", "/nonexistent")]);
        let dir = Dir {
            path: "/w".into(),
            kind: "worktree".into(),
            task_id: Some("t_1234".into()),
            note: None,
        };
        let t = Target {
            dir: "/w".into(),
            file: Some("a.rs".into()),
            line: Some(3),
        };
        let v: serde_json::Value =
            serde_json::from_str(&report_json(&env, &dir, &t, true).unwrap()).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["data"]["path"], "/w");
        // Where scripts written before the envelope read it.
        assert_eq!(v["path"], "/w");
        assert_eq!(v["taskId"], "t_1234");
        assert_eq!(v["editor"]["label"], "VS Code");
        assert_eq!(v["command"], json!(["/x/code", "/w", "-g", "/w/a.rs:3"]));
        assert_eq!(v["opened"], false);
        assert_eq!(v["lineDropped"], false);
    }
}
