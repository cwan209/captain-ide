//! Addresses as they leave the daemon. A connector's address can carry a password or a key; the
//! daemon needs it, but a page, a terminal or an agent does not.

const HIDDEN: &str = "•••";

/// `text` with the user, password and query of every address in it hidden.
#[must_use]
pub(super) fn shown(text: &str) -> String {
    let mut parts = text.split("://");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let end = part
            .find(|c: char| c.is_whitespace() || c == '"')
            .unwrap_or(part.len());
        let (address, after) = part.split_at(end);
        out.push_str("://");
        out.push_str(&hidden(address));
        out.push_str(after);
    }
    out
}

fn hidden(address: &str) -> String {
    let (place, query) = match address.split_once('?') {
        Some((p, q)) if !q.is_empty() => (p, format!("?{HIDDEN}")),
        _ => (address, String::new()),
    };
    let (host, path) = place.split_at(place.find('/').unwrap_or(place.len()));
    match host.rsplit_once('@') {
        Some((_, host)) => format!("{HIDDEN}@{host}{path}{query}"),
        None => format!("{place}{query}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_may_be_secret_in_an_address_is_hidden() {
        for (text, out) in [
            ("https://mcp.example.com/sse", "https://mcp.example.com/sse"),
            (
                "https://me:pw@mcp.example.com/a@b",
                "https://•••@mcp.example.com/a@b",
            ),
            ("https://me:p@w@x.dev", "https://•••@x.dev"),
            ("https://x.dev/sse?key=abc", "https://x.dev/sse?•••"),
            (
                "changed from https://a:b@x.dev/1 to https://c:d@x.dev/2 since sign-in",
                "changed from https://•••@x.dev/1 to https://•••@x.dev/2 since sign-in",
            ),
            ("write to a@b.c", "write to a@b.c"),
            ("", ""),
        ] {
            assert_eq!(shown(text), out);
        }
    }
}
