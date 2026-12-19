//! `capi open`: a one-time login link for the browser version (`web.login`, user only), opened in the
//! default browser on macOS (§9.4, §22.6). `--print` only prints it, e.g. to paste elsewhere; on
//! other systems it always prints.

use std::process::Command;

use captain_client::CallOptions;
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use crate::app::{Ctx, connect};
use crate::args::GlobalOpts;

pub const USAGE: &str = "capi open [--print]";

pub fn run(args: &[String], ctx: &mut Ctx<'_>, _g: &GlobalOpts) -> Result<i32, CaptainError> {
    let print = args.iter().any(|a| a == "--print");
    let conn = connect(&ctx.env)?;
    let got = conn.call("web.login", &json!({}), &CallOptions::default())?;
    let url = got
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| CaptainError::new(ErrorCode::Internal, "web.login returned no url"))?
        .to_owned();
    let write = |w: &mut dyn std::io::Write, s: &str| {
        w.write_all(s.as_bytes())
            .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("stdout: {e}")))
    };
    if print || !cfg!(target_os = "macos") {
        write(ctx.out, &format!("{url}\n"))?;
        return Ok(0);
    }
    // No shell: the URL is one argument.
    let status = Command::new("open")
        .arg(&url)
        .status()
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("open: {e}")))?;
    if !status.success() {
        return Err(
            CaptainError::new(ErrorCode::Internal, "could not open the browser")
                .with_hint("use `capi open --print` and paste the link"),
        );
    }
    write(
        ctx.out,
        "opened Captain in your browser (the link works once, for 60 s)\n",
    )?;
    Ok(0)
}
