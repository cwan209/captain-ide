//! The daemon on its own, for development until `capi daemon run` links it (L5):
//! `CAPTAIN_HOME=/tmp/c CAPTAIN_TEST=1 cargo run -p captain-daemon --example captaind`.

use std::process::ExitCode;

fn main() -> ExitCode {
    let code = captain_daemon::DaemonConfig::from_env()
        .and_then(captain_daemon::run_foreground)
        .unwrap_or_else(|e| e.exit_code());
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}
