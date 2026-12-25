//! The pages on this Mac an agent names in its closing words (`http://localhost:3000`): what a
//! person wants to open first. Agents stop their servers before they hand over, so each is asked
//! whether anything answers there. Platform-free.

use std::net::{TcpStream, ToSocketAddrs as _};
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
