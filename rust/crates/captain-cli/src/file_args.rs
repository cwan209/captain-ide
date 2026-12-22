//! `--brief-file <path>|-`: a param's text from a file or stdin.

use std::io::ErrorKind;

use captain_protocol::CaptainError;

use crate::args::{Files, Flag, usage};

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

/// How each param was given so far. `--brief a --brief-file b` used to drop one of the two without
/// a word.
#[derive(Debug, Default)]
pub struct Given(Vec<Flag>);

impl Given {
    pub fn note(&mut self, flag: &Flag) -> Result<(), CaptainError> {
        let clash = |f: &&Flag| f.target == flag.target && f.file != flag.file;
        if let Some(other) = self.0.iter().find(clash) {
            return Err(usage(format!(
                "give either --{} or --{}, not both",
                other.name, flag.name
            )));
        }
        self.0.push(flag.clone());
        Ok(())
    }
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
