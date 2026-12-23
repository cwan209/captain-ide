//! The variables a person's shell sets to reach the network from behind a company's proxy or its own
//! certificates. The daemon, the agents and the checks need them just as that shell does.

use std::collections::BTreeMap;

pub const NETWORK_ENV: [&str; 14] = [
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
    "NODE_EXTRA_CA_CERTS",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CURL_CA_BUNDLE",
    "REQUESTS_CA_BUNDLE",
    "GIT_SSL_CAINFO",
];

/// This machine, for `NO_PROXY`.
const HERE: [&str; 2] = ["127.0.0.1", "localhost"];

/// The network variables of `host`. With a proxy, this machine is left out of it: connectors and an
/// agent's own test server are on 127.0.0.1, where a company's proxy cannot reach them.
#[must_use]
pub fn network_env(host: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = NETWORK_ENV
        .iter()
        .filter_map(|k| Some(((*k).to_owned(), host.get(*k)?.clone())))
        .filter(|(_, v)| !v.is_empty())
        .collect();
    let direct = |k: &str| k.eq_ignore_ascii_case("no_proxy");
    if !out
        .keys()
        .any(|k| k.to_ascii_lowercase().ends_with("_proxy") && !direct(k))
    {
        return out;
    }
    let set = out.get("NO_PROXY").or_else(|| out.get("no_proxy"));
    let mut hosts: Vec<String> = set
        .map(|v| v.split(',').map(|h| h.trim().to_owned()).collect())
        .unwrap_or_default();
    hosts.retain(|h| !h.is_empty());
    if !hosts.iter().any(|h| h == "*") {
        for h in HERE {
            if !hosts.iter().any(|had| had == h) {
                hosts.push(h.to_owned());
            }
        }
    }
    // Programs differ in which of the two they read.
    for k in ["NO_PROXY", "no_proxy"] {
        out.insert(k.to_owned(), hosts.join(","));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        network_env(
            &pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        )
    }

    #[test]
    fn a_proxy_is_kept_and_this_machine_stays_out_of_it() {
        let env = of(&[
            ("https_proxy", "http://proxy.example:8080"),
            ("no_proxy", ".corp.example, localhost"),
            ("CAPTAIN_USER_KEY", "k"),
            ("HTTP_PROXY", ""),
        ]);
        assert_eq!(env["https_proxy"], "http://proxy.example:8080");
        assert_eq!(env["NO_PROXY"], ".corp.example,localhost,127.0.0.1");
        assert_eq!(env["no_proxy"], env["NO_PROXY"]);
        assert_eq!(env.len(), 3);
        assert_eq!(
            of(&[("ALL_PROXY", "x"), ("NO_PROXY", "*")])["NO_PROXY"],
            "*"
        );
    }

    #[test]
    fn without_a_proxy_nothing_is_added() {
        assert!(of(&[("HOME", "/h")]).is_empty());
        let certs = of(&[("NODE_EXTRA_CA_CERTS", "/ca.pem")]);
        assert_eq!(certs.len(), 1);
    }
}
