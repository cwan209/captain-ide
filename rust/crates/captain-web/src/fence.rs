//! What a page may reach. Two fences, so a hole in one is not enough: `WebKit`'s content rules check
//! every request, redirects included, and a policy sent with every file says the same to the page.

use serde_json::{Value, json};

/// The scheme the page's own files come from. Its pages have an origin of their own, so nothing the
/// app or the daemon serves counts as the same site.
pub const SCHEME: &str = "quoll-page";
/// The only host of [`SCHEME`].
pub const HOST: &str = "page";

/// Sent with every file. `connect-src` covers fetch, `EventSource` and web sockets; a form would
/// leave the page.
pub const POLICY: &str = "default-src 'self' https: data: blob: 'unsafe-inline' 'unsafe-eval'; \
     connect-src 'self' https: data: blob:; frame-src 'self' data: blob:; object-src 'none'; \
     base-uri 'self'; form-action 'none'";

/// Names and addresses of this machine and the networks around it. `WebKit` has already turned other
/// ways to write an address (`2130706433`, `0x7f.1`) into dots when it matches.
const NEAR: [&str; 14] = [
    "localhost[.:/]",
    "[^/]*\\.localhost[.:/]",
    "[^/]*\\.local[.:/]",
    "0\\.",
    "10\\.",
    "127\\.",
    "169\\.254\\.",
    "172\\.1[6-9]\\.",
    "172\\.2[0-9]\\.",
    "172\\.3[01]\\.",
    "192\\.168\\.",
    "100\\.[0-9]+\\.[0-9]+\\.[0-9]+[:/]",
    "\\[",
    "[^/.]+[:/]",
];

/// The content rules, in `WebKit`'s JSON: nothing, but the page's own files and `https` that does not
/// lead to a machine nearby.
#[must_use]
pub fn rules() -> String {
    let rule = |filter: &str, action: &str| -> Value {
        json!({"trigger": {"url-filter": filter}, "action": {"type": action}})
    };
    let own = [SCHEME, "https", "data", "blob", "about"];
    let mut rules = vec![rule(".*", "block")];
    rules.extend(own.map(|s| rule(&format!("^{s}:"), "ignore-previous-rules")));
    // A name and password in front of the host would hide it from the patterns.
    rules.push(rule("^https://[^/]*@", "block"));
    rules.extend(NEAR.map(|n| rule(&format!("^https://{n}"), "block")));
    Value::Array(rules).to_string()
}

/// Whether a link may go to the browser: a web address or a mail to write. Anything else could start
/// a program.
#[must_use]
pub fn is_link(url: &str) -> bool {
    let scheme = url.split(':').next().unwrap_or_default();
    ["https", "http", "mailto"].contains(&scheme.to_ascii_lowercase().as_str())
}

/// Whether the address is one of the page's own files.
#[must_use]
pub fn is_own(url: &str) -> bool {
    let rest = url.strip_prefix(SCHEME).and_then(|r| r.strip_prefix("://"));
    rest.and_then(|r| r.strip_prefix(HOST))
        .is_some_and(|r| r.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_blocked_before_anything_is_let_through() {
        let rules: Vec<Value> = serde_json::from_str(&rules()).unwrap();
        assert_eq!(rules[0]["trigger"]["url-filter"], ".*");
        assert_eq!(rules[0]["action"]["type"], "block");
        let through: Vec<&str> = rules
            .iter()
            .filter(|r| r["action"]["type"] == "ignore-previous-rules")
            .filter_map(|r| r["trigger"]["url-filter"].as_str())
            .collect();
        // No plain http and no web socket: the daemon speaks nothing else.
        assert_eq!(
            through,
            ["^quoll-page:", "^https:", "^data:", "^blob:", "^about:"]
        );
        assert_eq!(rules.last().unwrap()["action"]["type"], "block");
    }

    #[test]
    fn only_web_and_mail_links_leave() {
        assert!(is_link("https://example.com/a"));
        assert!(is_link("HTTP://localhost:3000"));
        assert!(is_link("mailto:a@example.com"));
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "vscode://x",
            "captain://task/1",
            "",
        ] {
            assert!(!is_link(bad), "{bad}");
        }
    }

    #[test]
    fn its_own_files_are_told_from_the_rest() {
        assert!(is_own("quoll-page://page/a/index.html#top"));
        for other in [
            "quoll-page://pages/a",
            "quoll-page:page/",
            "https://page/",
            "quoll-page://page",
        ] {
            assert!(!is_own(other), "{other}");
        }
    }
}
