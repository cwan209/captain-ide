//! `captain-desktop`: the desktop app (`--help` for the rest). Printing lives here: library code
//! may not print.

use std::process::ExitCode;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
fn main() -> ExitCode {
    use captain_desktop::app::args::{Launch, USAGE, parse};
    use std::io::Write;
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse(&args) {
        Launch::Help => {
            let _ = write!(std::io::stdout(), "{USAGE}");
            ExitCode::SUCCESS
        }
        Launch::Version => {
            let _ = writeln!(
                std::io::stdout(),
                "captain-desktop {}",
                env!("CARGO_PKG_VERSION")
            );
            ExitCode::SUCCESS
        }
        Launch::Bad(msg) => {
            let _ = write!(std::io::stderr(), "{msg}");
            ExitCode::from(2)
        }
        Launch::Notify(asks) => notify(&asks),
        Launch::Window | Launch::Panes(_) => captain_desktop::app::main(&args),
    }
}

/// Prints the cards it told of, for the daemon.
#[cfg(any(target_os = "macos", captain_desktop_linux))]
fn notify(asks: &[String]) -> ExitCode {
    use captain_desktop::app::closed;
    use std::io::Write;
    let env = captain_client::Env::from_process();
    let failed = |why: &str| {
        let _ = writeln!(std::io::stderr(), "captain-desktop: {why}");
    };
    match closed::read(&env, asks) {
        Ok(None) => {}
        Ok(Some((note, covered))) => closed::post(env, note, move |out| match out {
            Ok(()) => {
                let _ = writeln!(std::io::stdout(), "{}", covered.join("\n"));
            }
            Err(why) => {
                failed(&why);
                // On macOS the app's own end is always a success.
                std::process::exit(1);
            }
        }),
        Err(why) => {
            failed(&why);
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

#[cfg(not(any(target_os = "macos", captain_desktop_linux)))]
fn main() -> ExitCode {
    use std::io::Write;
    let _ = writeln!(
        std::io::stderr(),
        "captain-desktop runs on macOS (on Linux, build with RUSTFLAGS=\"--cfg captain_desktop_linux\")"
    );
    ExitCode::FAILURE
}
