//! String helpers that measure like JavaScript (UTF-16 code units), so limits and fingerprints
//! match the TS daemon's for the same text.

/// `s.length` in JavaScript.
#[must_use]
pub fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `s.slice(0, n)` in JavaScript, except that a surrogate pair is never split.
#[must_use]
pub fn js_prefix(s: &str, n: usize) -> &str {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        units += c.len_utf16();
        if units > n {
            return s.get(..i).unwrap_or(s);
        }
    }
    s
}

/// 32-bit FNV-1a over UTF-16 code units, hex: a short stable fingerprint, not a security boundary.
#[must_use]
pub fn fnv1a(text: &str) -> String {
    let mut h: u32 = 0x811c_9dc5;
    for unit in text.encode_utf16() {
        h ^= u32::from(unit);
        h = h.wrapping_mul(0x0100_0193);
    }
    format!("{h:08x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_like_js() {
        assert_eq!(js_len("a中😀"), 4);
        assert_eq!(js_prefix("a中😀b", 2), "a中");
        assert_eq!(js_prefix("a中😀b", 3), "a中");
        assert_eq!(js_prefix("a中😀b", 4), "a中😀");
        assert_eq!(fnv1a(""), "811c9dc5");
    }
}
