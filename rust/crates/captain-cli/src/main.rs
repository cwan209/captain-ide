use std::io::{Read, Write};
use std::process::ExitCode;

use captain_cli::app::{Ctx, main as capi_main};
use captain_cli::args::Files;
use captain_cli::output::Watched;
use captain_client::Env;

struct RealFiles;

impl Files for RealFiles {
    fn read_file(&self, path: &str) -> std::io::Result<String> {
        std::fs::read_to_string(path)
    }
    fn read_stdin(&self) -> std::io::Result<String> {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        Ok(s)
    }
}

fn main() -> ExitCode {
    let argv: Result<Vec<String>, _> = std::env::args_os()
        .skip(1)
        .map(std::ffi::OsString::into_string)
        .collect();
    let argv = match argv {
        Ok(argv) => argv,
        Err(bad) => {
            let _ = writeln!(
                std::io::stderr(),
                "capi: an argument is not UTF-8 text: {} [usage]",
                bad.to_string_lossy()
            );
            return ExitCode::from(2);
        }
    };
    // Unlocked handles lock per write: holding the locks for the whole process blocked every
    // other thread's logging under `capi daemon run` (a tokio worker hung in its first log line).
    let mut out = Watched::new(std::io::stdout());
    let mut err = std::io::stderr();
    let mut ctx = Ctx {
        env: Env::from_process(),
        out: &mut out,
        err: &mut err,
        files: &RealFiles,
    };
    let mut code = capi_main(&argv, &mut ctx);
    if let Some(e) = out.failure() {
        let done = if code == 0 {
            " The command itself went through."
        } else {
            ""
        };
        let _ = writeln!(err, "capi: could not write all of the output: {e}.{done}");
        code = code.max(1);
    }
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}
