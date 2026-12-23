//! `capi daemon …`. Rust ships one binary: `capi daemon run` is `captaind` in the foreground (what
//! the black-box harness and the `LaunchAgent` start), from `captain-daemon`. The CLI code never
//! calls the daemon otherwise. The `LaunchAgent` verbs come with the upkeep port.

use captain_protocol::CaptainError;

use crate::app::Ctx;
use crate::args::{GlobalOpts, usage};

pub const USAGE: &str = crate::upkeep::DAEMON_USAGE;

pub fn run(args: &[String], ctx: &mut Ctx<'_>, g: &GlobalOpts) -> Result<i32, CaptainError> {
    // It was taken and passed over: `capi daemon stop --dry-run` stopped Captain.
    if g.dry_run {
        return Err(usage(
            "capi daemon has no dry run; run it without --dry-run",
        ));
    }
    match args.first().map(String::as_str) {
        Some("run") => captain_daemon::run_foreground(captain_daemon::DaemonConfig::from_env()?),
        Some(
            verb @ ("install" | "check" | "check-home" | "start" | "stop" | "restart" | "status"
            | "logs" | "uninstall"),
        ) => crate::upkeep::daemon_verb(verb, ctx, g),
        _ => Err(usage("which daemon command?").with_hint(USAGE)),
    }
}
