use std::io::Read;
use std::process::ExitCode;

use captain_cli::app::{Ctx, main as capi_main};
use captain_cli::args::Files;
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
    let argv: Vec<String> = std::env::args().skip(1).collect();
    // Unlocked handles lock per write: holding the locks for the whole process blocked every
    // other thread's logging under `capi daemon run` (a tokio worker hung in its first log line).
    let mut out = std::io::stdout();
    let mut err = std::io::stderr();
    let mut ctx = Ctx {
        env: Env::from_process(),
        out: &mut out,
        err: &mut err,
        files: &RealFiles,
    };
    let code = capi_main(&argv, &mut ctx);
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}
