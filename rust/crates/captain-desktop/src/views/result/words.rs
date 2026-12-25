//! What of an agent's closing words the 产出 page shows at once (Luke 12/25, about six tables named
//! once in a paragraph and five bullets: "重点不明"): the first paragraph. The rest is one press
//! away. Platform-free.

/// Words this short are read at a glance: nothing of them is folded.
const SHORT: usize = 160;

/// `text` as what shows at once and what folds away; the second is empty when nothing does.
#[must_use]
pub fn split(text: &str) -> (&str, &str) {
    let text = text.trim();
    if text.chars().count() <= SHORT {
        return (text, "");
    }
    let mut fenced = false;
    let mut at = 0;
    let mut said = false;
    for line in text.split_inclusive('\n') {
        let words = line.trim();
        // An empty line in a code block ends no paragraph.
        if words.starts_with("```") || words.starts_with("~~~") {
            fenced = !fenced;
        }
        if words.is_empty() && !fenced && said {
            return (text[..at].trim_end(), text[at..].trim());
        }
        if !words.is_empty() {
            said = leads(words);
        }
        at += line.len();
    }
    (text, "")
}

/// Whether a paragraph may end after this line: a heading or `试一下：` is about what follows it.
fn leads(line: &str) -> bool {
    let line = line.trim_end_matches(['*', '_']);
    !line.starts_with('#')
        && !line.ends_with(['：', ':'])
        && line.chars().any(char::is_alphanumeric)
        || line.starts_with("```")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn long() -> String {
        "- 备份时要一起复制两个文件。\n".repeat(20)
    }

    #[test]
    fn the_first_paragraph_shows_and_the_rest_folds() {
        let (rest, text) = (
            long(),
            format!("6 张表建好了。\n运行一条命令即可。\n\n{}", long()),
        );
        assert_eq!(
            split(&text),
            ("6 张表建好了。\n运行一条命令即可。", rest.trim())
        );
    }

    #[test]
    fn short_words_and_one_paragraph_stay_whole() {
        assert_eq!(
            split(" 好了。\n\n打开 a.html。 "),
            ("好了。\n\n打开 a.html。", "")
        );
        let one = "长".repeat(500);
        assert_eq!(split(&one), (&*one, ""));
    }

    #[test]
    fn a_heading_or_a_line_that_leads_in_keeps_what_follows() {
        let rest = long();
        let lead = "## 结果\n\n**试一下：**\n\n```bash\na\n\nb\n```";
        assert_eq!(split(&format!("{lead}\n\n{rest}")), (lead, rest.trim()));
    }
}
