//! `--brief-file <path>|-`: a param's text from a file or stdin.

use std::io::ErrorKind;

use captain_protocol::CaptainError;
use serde_json::Value;

use crate::args::{CommandSpec, Files, Flag, usage};

pub fn read_file_arg(files: &dyn Files, path: &str, flag: &str) -> Result<String, CaptainError> {
    let r = if path == "-" {
        files.read_stdin()
    } else {
        files.read_file(path)
    };
    r.map_err(|e| {
        let what = if path == "-" { "stdin" } else { path };
        // It read as a missing file (exploratory testing 12/22).
        if e.kind() == ErrorKind::InvalidData {
            return usage(format!("{flag}: {what} is not UTF-8 text"))
                .with_hint("save it as UTF-8, then try again");
        }
        usage(format!("{flag}: cannot read {what}")).with_hint("use - to read from stdin")
    })
}

/// More than these help nobody; `--help` has them all.
const MOST_OPTIONS: usize = 4;

/// How each param was given so far. `--brief a --brief-file b` used to drop one of the two without
/// a word.
#[derive(Debug, Default)]
pub struct Given(Vec<Flag>);

impl Given {
    /// Says whether its param was given before.
    pub fn note(&mut self, flag: &Flag) -> Result<bool, CaptainError> {
        let clash = |f: &&Flag| f.target == flag.target && f.file != flag.file;
        if let Some(other) = self.0.iter().find(clash) {
            return Err(usage(format!(
                "give either --{} or --{}, not both",
                other.name, flag.name
            )));
        }
        let again = self.0.iter().any(|f| f.target == flag.target);
        self.0.push(flag.clone());
        Ok(again)
    }

    /// What a stray word was probably meant for: `ask answer a_1 red` wants `--text`. The required
    /// options that are missing, else those there are.
    #[must_use]
    pub fn options_left(&self, spec: &CommandSpec) -> String {
        let positional = |f: &Flag| {
            spec.positional
                .iter()
                .any(|(k, _)| f.target == [k.as_str()])
        };
        let mut left: Vec<&Flag> = spec
            .flags
            .iter()
            .filter(|f| !f.file && !f.duration && f.target.len() == 1 && !positional(f))
            .filter(|f| !self.0.iter().any(|g| g.target == f.target))
            .collect();
        // `--task` is `--task-id`.
        left.dedup_by(|b, a| a.target == b.target);
        let needed: Vec<&Flag> = left.iter().copied().filter(|f| !f.field.optional).collect();
        let shown = if needed.is_empty() { left } else { needed };
        if shown.is_empty() || shown.len() > MOST_OPTIONS {
            return String::new();
        }
        let names: Vec<String> = shown.iter().map(|f| format!("--{}", f.name)).collect();
        format!(" Other values go with an option: {}", names.join(", "))
    }
}

/// A flag given again used to replace the first one without a word: `task new --acceptance a
/// --acceptance b` made a task that was checked for `b` only (Mac mini 12/22). Criteria stand one
/// per line, so those add up; any other text or number has to be given once.
pub fn twice(flag: &Flag, prev: &Value, value: Value) -> Result<Value, CaptainError> {
    match (prev, &value) {
        (Value::String(a), Value::String(b)) if a != b => {
            if flag.target.last().is_some_and(|t| t == "acceptance") {
                return Ok(Value::String(format!("{}\n{b}", a.trim_end())));
            }
        }
        (Value::Number(a), Value::Number(b)) if a != b => {}
        _ => return Ok(value),
    }
    Err(usage(format!("--{} given twice", flag.name))
        .with_hint(format!("give --{} once", flag.name)))
}

/// `--brief -` made a task whose whole brief was a dash, and dropped what was piped in (I62, 12/23).
pub fn dash_is_no_text(flag: &Flag, spec: &CommandSpec, v: &Value) -> Result<(), CaptainError> {
    if flag.file || v.as_str() != Some("-") {
        return Ok(());
    }
    let twin = spec
        .flags
        .iter()
        .find(|f| f.file && f.target == flag.target);
    twin.map_or(Ok(()), |f| {
        Err(usage(format!("--{} is the text itself, not -", flag.name))
            .with_hint(format!("to read it from stdin: --{} -", f.name)))
    })
}

#[cfg(test)]
mod tests {
    use std::io::{Error, Result};

    use super::*;

    struct Broken(ErrorKind);
    impl Files for Broken {
        fn read_file(&self, _: &str) -> Result<String> {
            Err(Error::from(self.0))
        }
        fn read_stdin(&self) -> Result<String> {
            Err(Error::from(self.0))
        }
    }

    #[test]
    fn a_file_that_is_not_text_is_not_called_missing() {
        let says = |kind, path| {
            read_file_arg(&Broken(kind), path, "--brief-file")
                .unwrap_err()
                .body
                .message
        };
        assert_eq!(
            says(ErrorKind::InvalidData, "a.bin"),
            "--brief-file: a.bin is not UTF-8 text"
        );
        assert_eq!(
            says(ErrorKind::InvalidData, "-"),
            "--brief-file: stdin is not UTF-8 text"
        );
        assert_eq!(
            says(ErrorKind::NotFound, "a.md"),
            "--brief-file: cannot read a.md"
        );
    }
}
