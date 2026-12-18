//! JS string semantics the ported messages rely on (lengths and slices count UTF-16 units).

/// The first `n` UTF-16 code units of `s` (JS `slice(0, n)`), cut on a char boundary.
#[must_use]
pub fn utf16_prefix(s: &str, n: usize) -> &str {
    let mut units = 0;
    for (i, ch) in s.char_indices() {
        units += ch.len_utf16();
        if units > n {
            return s.get(..i).unwrap_or(s);
        }
    }
    s
}

/// `text.length <= max ? text : text.slice(0, max) + '…'`.
#[must_use]
pub fn clip(text: &str, max: usize) -> String {
    if text.encode_utf16().count() <= max {
        text.to_owned()
    } else {
        format!("{}…", utf16_prefix(text, max))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_utf16_units() {
        assert_eq!(utf16_prefix("ab😀c", 3), "ab");
        assert_eq!(utf16_prefix("ab😀c", 4), "ab😀");
        assert_eq!(utf16_prefix("abc", 60), "abc");
        assert_eq!(clip("abcdef", 3), "abc…");
        assert_eq!(clip("abc", 3), "abc");
    }
}
