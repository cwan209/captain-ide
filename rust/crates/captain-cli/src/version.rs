//! `capi --version`: the release this program came from. The build's files say it (`VERSION`,
//! `BUILD_HASH` next to `bin/`), so it is this program's own, whatever install `CAPTAIN_HOME` names.

use std::path::Path;

use captain_client::Env;
use captain_protocol::PROTOCOL_VERSION;
use serde_json::{Value, json};

use crate::app::Ctx;
use crate::output::print_result;
use crate::upkeep::layout::{VERSION_FILE, read_build_file};

#[must_use]
pub fn asked(word: Option<&str>) -> bool {
    matches!(word, Some("--version" | "-V" | "version"))
}

#[must_use]
pub fn info(env: &Env) -> Value {
    let exe = std::env::current_exe().and_then(std::fs::canonicalize).ok();
    let build = exe.as_deref().and_then(Path::parent).and_then(Path::parent);
    let tag = build.and_then(|d| read_build_file(d, VERSION_FILE));
    json!({
        "version": tag.as_deref().map(|t| t.strip_prefix('v').unwrap_or(t)),
        "build": build
            .and_then(|d| read_build_file(d, "BUILD_HASH"))
            .unwrap_or_else(|| env.build_hash()),
        "protocol": PROTOCOL_VERSION,
    })
}

/// `capi 0.3.2 (build 1a2b3c4d)`; a build made here has no release to name.
#[must_use]
pub fn line(info: &Value) -> String {
    let of = |k: &str| info.get(k).and_then(Value::as_str);
    format!(
        "capi {} (build {})",
        of("version").unwrap_or("local build"),
        of("build").unwrap_or("unknown")
    )
}

pub fn print(ctx: &mut Ctx<'_>, as_json: bool) {
    let info = info(&ctx.env);
    if as_json {
        print_result(ctx.out, &info, true, None);
    } else {
        let _ = writeln!(ctx.out, "{}", line(&info));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_build_says_so() {
        let release = json!({"version": "0.3.2", "build": "1a2b"});
        assert_eq!(line(&release), "capi 0.3.2 (build 1a2b)");
        let local = json!({"version": null, "build": "dev"});
        assert_eq!(line(&local), "capi local build (build dev)");
    }
}
