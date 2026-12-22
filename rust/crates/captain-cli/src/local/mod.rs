//! Hand-written commands that must work without the generated table (TECH_DESIGN §4.7): `capi hook`
//! (spools when captaind is down), `capi daemon run`, `capi run attach`. Everything else is
//! generated from the method table.

pub mod attach;
pub mod daemon;
pub mod hook;
pub mod hook_bash;
pub mod hook_keep_out;
mod hook_mcp;
pub mod hook_writes;
pub mod mcp;
pub mod open;
pub mod task_open;
pub mod tui;

use captain_protocol::CaptainError;

use crate::app::Ctx;
use crate::args::GlobalOpts;

pub type Run = fn(&[String], &mut Ctx<'_>, &GlobalOpts) -> Result<i32, CaptainError>;

#[derive(Debug)]
pub struct LocalCommand {
    pub path: &'static [&'static str],
    pub summary: &'static str,
    pub usage: &'static str,
    pub run: Run,
}

pub const LOCAL_COMMANDS: &[LocalCommand] = &[
    LocalCommand {
        path: &["hook"],
        summary: "Deliver an agent hook payload (stdin) to the daemon; spools when it is down. Never fails.",
        usage: "capi hook <event>   (run by agent hooks, not by hand)",
        run: hook::run,
    },
    LocalCommand {
        path: &["daemon"],
        summary: "Run captaind in the foreground (`capi daemon run`).",
        usage: daemon::USAGE,
        run: daemon::run,
    },
    LocalCommand {
        path: &["run", "attach"],
        summary: "Put a run's terminal in this one (raw passthrough). Ctrl+] detaches; the agent keeps running.",
        usage: attach::USAGE,
        run: attach::run,
    },
    LocalCommand {
        path: &["mcp"],
        summary: "Captain's MCP server on stdio for outside AI clients; forwards to the daemon with CAPTAIN_TOKEN.",
        usage: mcp::USAGE,
        run: mcp::run,
    },
    LocalCommand {
        path: &["open"],
        summary: "Open the browser version with a one-time login link (--print only prints it).",
        usage: open::USAGE,
        run: open::run,
    },
    LocalCommand {
        path: &["panel"],
        summary: "A TUI pane program: the sidebar, Captain's terminal, or a task's agent terminal.",
        usage: crate::panel::USAGE,
        run: crate::panel::run,
    },
    LocalCommand {
        path: &["task", "open"],
        summary: "Open a task's code (its worktree, or a no-repo task's directory) in your editor or IDE.",
        usage: task_open::USAGE,
        run: task_open::run,
    },
    LocalCommand {
        path: &["tui"],
        summary: "Open the TUI: sidebar, Captain's terminal and a window per task, all real panes (^b d detaches).",
        usage: tui::USAGE,
        run: tui::run,
    },
    LocalCommand {
        path: &["upgrade"],
        summary: "Upgrade this install to the newest (or a given) signed release, Captain.app included.",
        usage: crate::upkeep::self_update::SELF_UPDATE_USAGE,
        run: crate::upkeep::run_self_update,
    },
    LocalCommand {
        path: &["self-update"],
        summary: "Old name of `capi upgrade`.",
        usage: crate::upkeep::self_update::SELF_UPDATE_USAGE,
        run: crate::upkeep::run_self_update,
    },
    LocalCommand {
        path: &["uninstall"],
        summary: "Remove the LaunchAgent, the capi shim and the installed builds; data stays unless --purge.",
        usage: crate::upkeep::uninstall::UNINSTALL_USAGE,
        run: crate::upkeep::run_uninstall,
    },
    LocalCommand {
        path: &["doctor"],
        summary: "Check what stops Captain from working on this machine, with a fix for each.",
        usage: crate::upkeep::doctor::DOCTOR_USAGE,
        run: crate::upkeep::doctor::run,
    },
];
