//! `capi daemon …`. Rust ships one binary: `capi daemon run` is `captaind` in the foreground (what
//! the black-box harness and the `LaunchAgent` start), from `captain-daemon`. The CLI code never
//! calls the daemon otherwise. The `LaunchAgent` verbs come with the upkeep port.

use captain_protocol::CaptainError;

use crate::app::Ctx;
use crate::args::{GlobalOpts, usage};

pub const USAGE: &str = "capi daemon run   (captaind in the foreground; stops on SIGTERM)";

pub fn run(args: &[String], _ctx: &mut Ctx<'_>, _g: &GlobalOpts) -> Result<i32, CaptainError> {
    match args.first().map(String::as_str) {
        Some("run") => captain_daemon::run_foreground(captain_daemon::DaemonConfig::from_env()?),
        Some(
            verb @ ("install" | "start" | "stop" | "restart" | "status" | "logs" | "uninstall"),
        ) => Err(
            usage(format!("`capi daemon {verb}` is not in the Rust capi yet"))
                .with_hint("use the TS capi for the LaunchAgent until the switch"),
        ),
        _ => Err(usage("which daemon command?").with_hint(USAGE)),
    }
}
