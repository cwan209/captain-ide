//! What `captain-desktop` was asked to do. Anything it does not know stops it before a window
//! opens: an unknown flag used to open the app on the default `~/.captain`, which attached a test
//! run to the person's own daemon.

/// The command line's meaning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    Window,
    /// G0's terminal grid, with these run ids (or `--local CMD`).
    Panes(Vec<String>),
    /// A notification for these asks, and no window: the daemon's call while the app is closed.
    Notify(Vec<String>),
    Help,
    Version,
    /// Print this and exit with a failure.
    Bad(String),
}

pub const USAGE: &str = "\
captain-desktop: the Captain desktop app

usage:
  captain-desktop              open the app on $CAPTAIN_HOME (default ~/.captain)
  captain-desktop --panes [RUN_ID…] | --panes --local CMD
                               the terminal-grid debugging window
  captain-desktop --notify ASK_ID…
                               one notification for these cards (captaind runs this)
  captain-desktop --help | --version

environment:
  CAPTAIN_HOME                 which Captain to connect to (its captaind socket lives there)
  CAPTAIN_DESKTOP_NO_START=1   do not start captaind when nothing answers
";

#[must_use]
pub fn parse(args: &[String]) -> Launch {
    // Older macOS Finder launches add a process serial number; it is not the person's.
    let args: Vec<&String> = args.iter().filter(|a| !a.starts_with("-psn_")).collect();
    let Some(first) = args.first() else {
        return Launch::Window;
    };
    match first.as_str() {
        "--panes" => Launch::Panes(args[1..].iter().map(|a| (*a).clone()).collect()),
        "--notify" => Launch::Notify(args[1..].iter().map(|a| (*a).clone()).collect()),
        "-h" | "--help" | "help" => Launch::Help,
        "-V" | "--version" | "version" => Launch::Version,
        other => Launch::Bad(format!(
            "captain-desktop: unknown argument `{other}`\n\n{USAGE}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Launch {
        parse(&a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn only_a_bare_command_opens_the_window() {
        assert_eq!(p(&[]), Launch::Window);
        assert_eq!(p(&["-psn_0_12345"]), Launch::Window);
        assert_eq!(p(&["--help"]), Launch::Help);
        assert_eq!(p(&["-h"]), Launch::Help);
        assert_eq!(p(&["--version"]), Launch::Version);
        assert_eq!(p(&["--panes", "r1"]), Launch::Panes(vec!["r1".into()]));
        assert_eq!(p(&["--notify", "a_1"]), Launch::Notify(vec!["a_1".into()]));
        assert!(matches!(p(&["--home", "/tmp/x"]), Launch::Bad(m) if m.contains("--home")));
        assert!(matches!(p(&["r_123"]), Launch::Bad(_)));
    }
}
