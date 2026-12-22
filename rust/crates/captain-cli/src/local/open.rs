//! `capi open`: a one-time login link for the browser version (`web.login`, user only), opened in the
//! default browser on macOS (§9.4, §22.6). `--print` only prints it, e.g. to paste elsewhere; on
//! other systems it always prints. `CAPTAIN_BROWSER` names the program to open it with instead, on
//! any system (tests use it so that nothing launches a real browser).

use std::process::Command;

use captain_client::{CallOptions, Connection, Env};
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use crate::app::{Ctx, connect};
use crate::args::GlobalOpts;
use crate::output::print_result;

pub const USAGE: &str = "capi open [--print] [--json]";

pub fn run(args: &[String], ctx: &mut Ctx<'_>, g: &GlobalOpts) -> Result<i32, CaptainError> {
    let print = args.iter().any(|a| a == "--print");
    let conn = connect(&ctx.env)?;
    let url = login_url(&conn)?;
    let write = |w: &mut dyn std::io::Write, s: &str| {
        w.write_all(s.as_bytes())
            .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("stdout: {e}")))
    };
    let opened = !print && launch(&ctx.env, &url)?;
    if g.json {
        print_result(ctx.out, &json!({"url": url, "opened": opened}), true, None);
        return Ok(0);
    }
    if !opened {
        write(ctx.out, &format!("{url}\n"))?;
        return Ok(0);
    }
    write(
        ctx.out,
        "opened Captain in your browser (the link works once, for 60 s)\n",
    )?;
    Ok(0)
}

/// A fresh one-time login link to the browser version's home page.
pub fn login_url(conn: &Connection) -> Result<String, CaptainError> {
    let got = conn.call("web.login", &json!({}), &CallOptions::default())?;
    got.get("url")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| CaptainError::new(ErrorCode::Internal, "web.login returned no url"))
}

/// Hands `url` to the browser. `Ok(false)`: there is no browser to hand it to here, so the caller
/// shows the link instead.
pub fn launch(env: &Env, url: &str) -> Result<bool, CaptainError> {
    let Some(program) = browser(env) else {
        return Ok(false);
    };
    // No shell: the URL is one argument.
    let status = Command::new(&program)
        .arg(url)
        .status()
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("{program}: {e}")))?;
    if !status.success() {
        return Err(
            CaptainError::new(ErrorCode::Internal, "could not open the browser")
                .with_hint("use `capi open --print` and paste the link"),
        );
    }
    Ok(true)
}

/// The program that opens an address here, if any.
#[must_use]
pub fn browser(env: &Env) -> Option<String> {
    match env.get("CAPTAIN_BROWSER") {
        Some(p) if !p.is_empty() => Some(p.to_owned()),
        _ => cfg!(target_os = "macos").then(|| "open".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captain_browser_wins_on_every_system() {
        let env = Env::from_pairs([("CAPTAIN_BROWSER", "true")]);
        assert_eq!(browser(&env).as_deref(), Some("true"));
        assert!(launch(&env, "http://127.0.0.1:1/auth?code=x").unwrap());
        let none = Env::from_pairs([]);
        let default = cfg!(target_os = "macos").then(|| "open".to_owned());
        assert_eq!(browser(&none), default);
    }
}
