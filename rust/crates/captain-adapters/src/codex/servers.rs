//! The MCP servers of the person's own Codex. A worker does not get them, as with Claude: they act
//! with the person's accounts. Codex has no switch for all of them, only one for each, by name.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::toml::table;
use crate::types::SpawnSpec;

/// The files Codex reads servers from: the person's, and the repository's.
fn files(host_env: &BTreeMap<String, String>, cwd: &str) -> [Option<PathBuf>; 2] {
    let var = |k: &str| host_env.get(k).filter(|v| !v.is_empty()).map(Path::new);
    let home = var("CODEX_HOME")
        .map(Path::to_owned)
        .or_else(|| var("HOME").map(|h| h.join(".codex")));
    [
        home.map(|h| h.join("config.toml")),
        Some(Path::new(cwd).join(".codex/config.toml")),
    ]
}

/// The first key of a dotted TOML key, and what follows it.
fn key(s: &str) -> Option<(String, &str)> {
    let s = s.trim_start();
    if let Some(rest) = s.strip_prefix('\'') {
        let (k, rest) = rest.split_once('\'')?;
        return Some((k.to_owned(), rest));
    }
    if s.starts_with('"') {
        let mut one = serde_json::Deserializer::from_str(s).into_iter::<String>();
        let k = one.next()?.ok()?;
        return Some((k, &s[one.byte_offset()..]));
    }
    let end = s
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .unwrap_or(s.len());
    (end > 0).then(|| (s[..end].to_owned(), &s[end..]))
}

/// The servers a config names, in a `[mcp_servers.name]` as Codex writes it, or a key like it.
fn named(config: &str) -> impl Iterator<Item = String> {
    let mut inside = false;
    config.lines().filter_map(move |line| {
        let line = line.trim_start();
        let header = line.strip_prefix('[');
        if inside && header.is_none() {
            return key(line)
                .filter(|(_, rest)| rest.trim_start().starts_with(['=', '.']))
                .map(|(k, _)| k);
        }
        let (table, rest) = key(header.unwrap_or(line))?;
        inside = header.is_some() && table == "mcp_servers" && rest.trim_start().starts_with(']');
        if table != "mcp_servers" {
            return None;
        }
        key(rest.trim_start().strip_prefix('.')?).map(|(k, _)| k)
    })
}

/// Switches off every server the person or the repository set up, unless they are let in.
pub(super) fn config(spec: &SpawnSpec) -> Option<String> {
    if spec.policy.no_user_mcp == Some(false) {
        return None;
    }
    let names: BTreeSet<String> = files(&spec.host_env, &spec.cwd)
        .into_iter()
        .flatten()
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .flat_map(|text| named(&text).collect::<Vec<_>>())
        .collect();
    let off = names
        .iter()
        .map(|n| (n, table([("enabled", "false".to_owned())])));
    (!names.is_empty()).then(|| format!("mcp_servers={}", table(off)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_server_is_found_however_it_is_written() {
        let config = r#"
model = "gpt-6.2-sol"
[mcp_servers.notion]
url = "https://mcp.notion.com/mcp"
[mcp_servers.notion.http_headers]
X = "1"
[ mcp_servers . "my \"own\" server" ]
command = "x"
[mcp_servers.'a.b'] # mine
[mcp_servers]
inline = { command = "y" }
dotted.command = "z"
[tools]
command = "none"
mcp_servers_of = 1
"#;
        let mut names: Vec<_> = named(config).collect();
        names.dedup();
        assert_eq!(
            names,
            ["notion", "my \"own\" server", "a.b", "inline", "dotted"]
        );
        let top: Vec<_> = named("mcp_servers.one.url = \"x\"").collect();
        assert_eq!(top, ["one"]);
    }
}
