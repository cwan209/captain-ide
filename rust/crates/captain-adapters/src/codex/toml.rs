//! Inline TOML for Codex's `-c key=value`. A dotted key with quotes in it is not understood there,
//! so tables whose keys are paths are written as one value.

/// A basic string. JSON escapes are TOML's too, but for DEL, which JSON leaves as it is.
pub(super) fn string(s: &str) -> String {
    serde_json::Value::from(s)
        .to_string()
        .replace('\u{7f}', "\\u007f")
}

pub(super) fn array(items: impl IntoIterator<Item = String>) -> String {
    format!("[{}]", items.into_iter().collect::<Vec<_>>().join(","))
}

pub(super) fn table<K: AsRef<str>>(entries: impl IntoIterator<Item = (K, String)>) -> String {
    let entries: Vec<String> = entries
        .into_iter()
        .map(|(k, v)| format!("{}={v}", string(k.as_ref())))
        .collect();
    format!("{{{}}}", entries.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_never_leaves_its_quotes() {
        assert_eq!(string("a\"b\\c\nd\u{7f}"), r#""a\"b\\c\nd\u007f""#);
        let t = table([("/a b", array([string("x")]))]);
        assert_eq!(t, r#"{"/a b"=["x"]}"#);
    }
}
