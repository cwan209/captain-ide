//! Text measured in terminal cells, where a CJK character takes two.

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Cut to `w` cells, with … when cut.
#[must_use]
pub fn fit(s: &str, w: usize) -> String {
    if s.width() <= w {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = UnicodeWidthChar::width(c).unwrap_or(0);
        if used + cw + 1 > w {
            break;
        }
        out.push(c);
        used += cw;
    }
    if w > 0 {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::fit;

    #[test]
    fn fit_cuts_wide_text_by_cells() {
        assert_eq!(fit("上线个人博客", 7), "上线个…");
        assert_eq!(fit("abc", 3), "abc");
    }
}
