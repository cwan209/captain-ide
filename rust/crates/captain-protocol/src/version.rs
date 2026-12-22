/// Wire protocol version, semver (docs/PROTOCOL.md). Must equal the newest snapshot's version.
pub const PROTOCOL_VERSION: &str = "1.42.0";

/// Whether a daemon accepts a client's `hello.protocol`: same major version. Within a major,
/// versions only add, so an older client still finds everything it calls.
#[must_use]
pub fn is_compatible_protocol(daemon: &str, client: &str) -> bool {
    match (major(daemon), major(client)) {
        (Some(d), Some(c)) => d == c,
        _ => false,
    }
}

fn major(v: &str) -> Option<&str> {
    let mut parts = v.split('.');
    let (Some(maj), Some(min), Some(patch), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    (digits(maj) && digits(min) && digits(patch)).then_some(maj)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_major_is_compatible() {
        assert!(is_compatible_protocol("1.19.0", "1.0.0"));
        assert!(is_compatible_protocol("1.0.0", "1.19.0"));
        assert!(!is_compatible_protocol("1.19.0", "2.0.0"));
        assert!(!is_compatible_protocol("1.19.0", "1.18"));
        assert!(!is_compatible_protocol("1.19.0", "v1.18.0"));
    }
}
