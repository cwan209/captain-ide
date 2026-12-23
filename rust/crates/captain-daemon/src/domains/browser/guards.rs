//! Where the shared browser may go (TECH_DESIGN §20.4). Pure functions, so the rules are tested
//! without a Chrome.
//!
//! - Captain's own ports (the web version and its confirm page) are blocked for every request,
//!   whoever drives: a page in this browser must never reach the UI that approves things.
//! - Agents navigate only to loopback hosts and the tree's `allowHosts`; reading is not limited.
//! - Only `http`, `https` and `about:blank` load; `file:`, `chrome:`, `devtools:`, `javascript:`
//!   and `data:` never do.

use url::{Host, Url};

/// Why a URL was refused; the text goes back to the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub String);

/// The loopback names and addresses: the dev servers agents test against.
fn is_loopback(host: &Host<&str>) -> bool {
    match host {
        Host::Domain(d) => {
            let d = d.trim_end_matches('.');
            d == "localhost" || d.ends_with(".localhost")
        }
        // 0.0.0.0 reaches the local machine on macOS and Linux.
        Host::Ipv4(ip) => ip.is_loopback() || ip.is_unspecified(),
        Host::Ipv6(ip) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
    }
}

/// A page served by this machine.
#[must_use]
pub fn is_local(url: &str) -> bool {
    Url::parse(url).is_ok_and(|u| {
        matches!(u.scheme(), "http" | "https") && u.host().is_some_and(|h| is_loopback(&h))
    })
}

/// What was meant by an address without a scheme, as people and agents write a dev server's:
/// `localhost:5173`. A URL parser takes `localhost` for the scheme.
#[must_use]
pub fn address(url: &str) -> String {
    let host = url.split(['/', '?', '#']).next().unwrap_or("");
    let port = host.rsplit_once(':').map(|(_, p)| p);
    let meant = host == "localhost"
        || port.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    if meant {
        format!("http://{url}")
    } else {
        url.to_owned()
    }
}

fn port_of(url: &Url) -> Option<u16> {
    url.port_or_known_default()
}

/// Any request at all (documents, scripts, fetches): refused when it targets one of Captain's
/// ports on this machine.
pub fn check_request(url: &str, captain_ports: &[u16]) -> Result<(), Refused> {
    let Ok(u) = Url::parse(url) else {
        return Ok(());
    };
    let (Some(host), Some(port)) = (u.host(), port_of(&u)) else {
        return Ok(());
    };
    if matches!(u.scheme(), "http" | "https" | "ws" | "wss")
        && is_loopback(&host)
        && captain_ports.contains(&port)
    {
        return Err(Refused(format!(
            "{url}: Captain's own port {port} is blocked in the shared browser"
        )));
    }
    Ok(())
}

/// A URL the person may load (address bar, `capi browser goto` as the user).
pub fn check_user_url(url: &str, captain_ports: &[u16]) -> Result<Url, Refused> {
    let u = Url::parse(url).map_err(|e| Refused(format!("{url}: not a URL ({e})")))?;
    match u.scheme() {
        "http" | "https" => {}
        "about" if u.path() == "blank" => return Ok(u),
        s => {
            return Err(Refused(format!(
                "{url}: {s}: URLs are blocked in the shared browser (http and https only)"
            )));
        }
    }
    check_request(u.as_str(), captain_ports)?;
    Ok(u)
}

/// Whether `host` (and port) is one an agent may act on: loopback, or listed in `allow`. An entry
/// with a port allows only that port; without one, every port of the host.
#[must_use]
pub fn agent_may_act_on(u: &Url, allow: &[String]) -> bool {
    let Some(host) = u.host() else {
        return u.scheme() == "about";
    };
    if is_loopback(&host) {
        return true;
    }
    let name = match &host {
        Host::Domain(d) => d.trim_end_matches('.').to_ascii_lowercase(),
        Host::Ipv4(ip) => ip.to_string(),
        Host::Ipv6(ip) => format!("[{ip}]"),
    };
    let port = port_of(u);
    allow.iter().any(|entry| match entry.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => {
            h == name && p.parse::<u16>().ok() == port
        }
        _ => *entry == name,
    })
}

/// A URL an agent may navigate to: what the person may, on a host it may act on.
pub fn check_agent_url(url: &str, allow: &[String], captain_ports: &[u16]) -> Result<Url, Refused> {
    let u = check_user_url(url, captain_ports)?;
    if agent_may_act_on(&u, allow) {
        return Ok(u);
    }
    Err(Refused(format!(
        "{}: agents may act only on localhost and this tree's allowed hosts ({})",
        u.host_str().unwrap_or(url),
        if allow.is_empty() {
            "none added".to_owned()
        } else {
            allow.join(", ")
        }
    )))
}

/// The host entry `browser.allow` stores: lowercase, no trailing dot.
#[must_use]
pub fn normalize_host(host: &str) -> String {
    host.trim().trim_end_matches('.').to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORTS: [u16; 2] = [4797, 4798];

    #[test]
    fn an_address_without_a_scheme_is_http() {
        for (url, meant) in [
            ("localhost:5173/a?b=c:1", "http://localhost:5173/a?b=c:1"),
            ("localhost", "http://localhost"),
            ("127.0.0.1:80", "http://127.0.0.1:80"),
            ("[::1]:3000", "http://[::1]:3000"),
            ("https://a.b:1/", "https://a.b:1/"),
            ("about:blank", "about:blank"),
            ("file:///etc/passwd", "file:///etc/passwd"),
            ("javascript:1", "http://javascript:1"),
            ("javascript:alert(1)", "javascript:alert(1)"),
            ("", ""),
        ] {
            assert_eq!(address(url), meant);
        }
    }

    #[test]
    fn local_is_this_machine_only() {
        for (url, local) in [
            ("http://localhost:5173/a", true),
            ("https://app.localhost/", true),
            ("http://[::1]:3000/", true),
            ("https://example.com/localhost", false),
            ("http://localhost.example.com/", false),
            ("about:blank", false),
            ("", false),
        ] {
            assert_eq!(is_local(url), local, "{url}");
        }
    }

    #[test]
    fn captain_ports_are_blocked_on_every_loopback_spelling() {
        for u in [
            "http://127.0.0.1:4797/",
            "http://localhost:4797/ws",
            "http://LOCALHOST:4798/confirm",
            "http://127.1.2.3:4797/",
            "http://0.0.0.0:4797/",
            "http://[::1]:4797/",
            "http://[::ffff:127.0.0.1]:4797/",
            "http://2130706433:4797/",
            "http://0x7f000001:4797/",
            "ws://localhost:4797/ws",
            "http://app.localhost:4797/",
        ] {
            assert!(check_request(u, &PORTS).is_err(), "{u} should be blocked");
        }
        assert!(check_request("http://127.0.0.1:5173/", &PORTS).is_ok());
        assert!(check_request("https://example.com:4797/", &PORTS).is_ok());
    }

    #[test]
    fn only_web_schemes_load() {
        for u in [
            "file:///etc/passwd",
            "chrome://settings",
            "devtools://devtools/bundled/inspector.html",
            "javascript:alert(1)",
            "data:text/html,hi",
            "view-source:http://localhost:5173/",
            "about:config",
        ] {
            assert!(check_user_url(u, &PORTS).is_err(), "{u} should be refused");
        }
        assert!(check_user_url("about:blank", &PORTS).is_ok());
        assert!(check_user_url("https://example.com/", &PORTS).is_ok());
    }

    #[test]
    fn agents_act_on_loopback_and_allowed_hosts_only() {
        let allow = vec!["staging.example.com".to_owned(), "api.test:8443".to_owned()];
        assert!(check_agent_url("http://localhost:5173/x", &[], &PORTS).is_ok());
        assert!(check_agent_url("http://127.0.0.1:3000/", &[], &PORTS).is_ok());
        assert!(check_agent_url("https://staging.example.com/a", &allow, &PORTS).is_ok());
        assert!(check_agent_url("https://STAGING.example.com./a", &allow, &PORTS).is_ok());
        assert!(check_agent_url("https://api.test:8443/", &allow, &PORTS).is_ok());
        assert!(check_agent_url("https://api.test/", &allow, &PORTS).is_err());
        assert!(check_agent_url("https://evil.example.com/", &allow, &PORTS).is_err());
        assert!(check_agent_url("https://example.com/", &allow, &PORTS).is_err());
        // Loopback is allowed, Captain's port on it is not.
        assert!(check_agent_url("http://localhost:4797/", &allow, &PORTS).is_err());
    }
}
