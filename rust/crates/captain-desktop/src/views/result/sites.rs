//! The pages on this Mac an agent names in its closing words (`http://localhost:3000`): what a
//! person wants to open first. Agents stop their servers before they hand over, so each is asked
//! whether anything answers there. Platform-free.

use std::net::{TcpStream, ToSocketAddrs as _};
use std::path::Path;
use std::time::Duration;

const MOST: usize = 3;
/// It is this machine: what is there answers at once.
const PATIENCE: Duration = Duration::from_millis(300);
const HOSTS: [&str; 3] = ["localhost", "127.0.0.1", "0.0.0.0"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    /// As written, to open.
    pub url: String,
    pub port: u16,
}

impl Site {
    /// `localhost:3000/admin`.
    #[must_use]
    pub fn name(&self) -> &str {
        self.url.split_once("://").map_or(&self.url, |(_, n)| n)
    }

    /// Whether a program listens there now. Blocks for up to [`PATIENCE`] per address.
    #[must_use]
    pub fn answers(&self) -> bool {
        // A dev server may listen on IPv6 only, so by name.
        let Ok(mut at) = ("localhost", self.port).to_socket_addrs() else {
            return false;
        };
        at.any(|a| TcpStream::connect_timeout(&a, PATIENCE).is_ok())
    }
}

/// The first few in `text`, one per port.
#[must_use]
pub fn read(text: &str) -> Vec<Site> {
    let mut out: Vec<Site> = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("http") {
        let here = &rest[at..];
        rest = &here[4..];
        if let Some(site) = site(here)
            && out.len() < MOST
            && !out.iter().any(|s| s.port == site.port)
        {
            out.push(site);
        }
    }
    out
}

fn site(text: &str) -> Option<Site> {
    let (scheme, after) = text.split_once("://")?;
    let default = match scheme {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    // Chinese goes on right after an address, without a space.
    let ends = |c: char| !c.is_ascii_graphic() || "\"'`<>()[]{}|\\*".contains(c);
    let whole = after.split(ends).next()?;
    let whole = whole.trim_end_matches(['.', ',', ';', ':', '!', '?', '/']);
    let place = whole.split(['/', '?', '#']).next()?;
    let (host, port) = match place.split_once(':') {
        Some((host, port)) => (host, port.parse().ok()?),
        None => (place, default),
    };
    HOSTS.contains(&host).then(|| Site {
        // `0.0.0.0` is where a server listens, no address to open.
        url: format!("{scheme}://{}", whole.replacen("0.0.0.0", "localhost", 1)),
        port,
    })
}

/// Programs that serve a page by themselves, given a file or a subcommand.
const SERVERS: [&str; 12] = [
    "node", "deno", "bun", "python", "python3", "uvicorn", "flask", "ruby", "php", "java", "go",
    "cargo",
];
/// Programs that run what a project named.
const RUNNERS: [&str; 7] = ["npm", "pnpm", "yarn", "make", "just", "docker", "npx"];
const STARTS: [&str; 7] = ["start", "serve", "server", "dev", "preview", "up", "run"];
/// What a runner does besides starting: `npm run build`.
const NO_START: [&str; 9] = [
    "test", "tests", "lint", "build", "install", "migrate", "seed", "check", "init",
];

/// The command in backticks that starts the page, among the agent's words.
#[must_use]
pub fn start(text: &str) -> Option<String> {
    let spans = text.split('`').skip(1).step_by(2).map(str::trim);
    spans.filter(|s| starts(s)).map(str::to_owned).next()
}

/// Of the answers of its subtasks, the command that starts one of `sites`: a leader often names the
/// address alone (real run, 12/25).
#[must_use]
pub fn start_below<'a>(
    sites: &[Site],
    answers: impl DoubleEndedIterator<Item = &'a str>,
) -> Option<String> {
    let same = |text: &str| {
        read(text)
            .iter()
            .any(|s| sites.iter().any(|w| w.port == s.port))
    };
    answers
        .rev()
        .find_map(|text| start(text).filter(|_| same(text)))
}

fn starts(command: &str) -> bool {
    // It is copied into a terminal: one line, nothing hidden after it.
    if command.contains(['\n', '\r', ';', '|', '&', '$', '>', '<']) {
        return false;
    }
    // `PORT=3000 npm start`
    let mut words = command.split_whitespace().skip_while(|w| w.contains('='));
    let Some(program) = words.next() else {
        return false;
    };
    let rest: Vec<&str> = words.collect();
    let parts = || rest.iter().flat_map(|w| w.split([':', '-', '.', '/']));
    if parts().any(|w| NO_START.contains(&w)) || rest.is_empty() {
        return false;
    }
    SERVERS.contains(&program)
        || (RUNNERS.contains(&program) && parts().any(|w| STARTS.contains(&w)))
}

/// `command` for a terminal that is anywhere.
#[must_use]
pub fn from_anywhere(command: &str, dir: &Path) -> String {
    let dir = dir.to_string_lossy();
    if dir.is_empty() {
        return command.to_owned();
    }
    format!("cd '{}' && {command}", dir.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urls(text: &str) -> Vec<String> {
        read(text).into_iter().map(|s| s.url).collect()
    }

    #[test]
    fn the_addresses_on_this_machine() {
        let text = "在http://localhost:3000打开，后台是 `http://localhost:3000/admin`；\
            接口 [这里](http://0.0.0.0:8080/v1?a=1)。文档 https://localhost.example.com:1 和 https://a.b。";
        assert_eq!(
            urls(text),
            ["http://localhost:3000", "http://localhost:8080/v1?a=1"]
        );
        assert_eq!(
            urls("**http://127.0.0.1:5173/**."),
            ["http://127.0.0.1:5173"]
        );
        assert!(urls("http, http://, http://localhost:99999, https").is_empty());
        assert_eq!(
            read("http://localhost:3000/a")[0].name(),
            "localhost:3000/a"
        );
    }

    #[test]
    fn the_command_that_starts_it() {
        let found = |t: &str| start(t);
        let of = |c: &str| {
            found(&format!(
                "先 `npm run db:migrate`，再跑 `{c}`，打开 `index.html`。"
            ))
        };
        for c in [
            "npm start",
            "npm run dev",
            "node server.js",
            "PORT=1 pnpm dev",
            "docker compose up",
        ] {
            assert_eq!(of(c).as_deref(), Some(c));
        }
        for c in [
            "npm test",
            "npm run build",
            "npm ci",
            "node",
            "npm start; rm -rf x",
            "getDb()",
            "X=1",
        ] {
            assert_eq!(of(c), None, "{c}");
        }
        assert_eq!(found("npm start"), None);
        assert_eq!(
            from_anywhere("npm start", Path::new("/a/it's")),
            r"cd '/a/it'\''s' && npm start"
        );
        assert_eq!(from_anywhere("npm start", Path::new("")), "npm start");
    }

    #[test]
    fn a_subtask_names_the_command_its_leader_left_out() {
        let sites = read("http://localhost:3000");
        let below = |answers: &[&str]| start_below(&sites, answers.iter().copied());
        let page = "`npm start`, http://localhost:3000/";
        assert_eq!(below(&[page, "Tables."]).as_deref(), Some("npm start"));
        assert_eq!(
            below(&["`npm start`, http://localhost:4000", "`npm start`"]),
            None
        );
    }

    #[test]
    fn it_knows_whether_something_listens() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let site = Site {
            url: String::new(),
            port,
        };
        assert!(site.answers());
        drop(l);
        assert!(!site.answers());
    }
}
