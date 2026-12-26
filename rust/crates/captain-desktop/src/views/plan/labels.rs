//! The headings and task facts `plan.get` writes are English: PLAN.md is also the agents' file and
//! matches the TS daemon byte for byte. The rendered page is for the person, so it reads them in
//! Chinese, as the TUI does (in English it shows them as written) (`captain-cli` `panel/task/markdown.rs` `shown`, #267); the source view
//! keeps the file as it is. Comments anchor to byte offsets in the file, so offsets are mapped
//! across the swap.

use std::ops::Range;

use crate::ui::nesting::Nesting;

/// The heading over a task's acceptance criteria. The page calls them that in both languages (Luke
/// 12/25).
const DONE_WHEN: (&str, &str) = ("**Done when**", "**Acceptance Criteria**");

/// Whole lines `plan.get` writes, and what the page shows instead.
const LABELS: [(&str, &str); 7] = [
    ("## Plan", "## 计划"),        // lang: as-is
    ("## Tasks", "## 任务"),       // lang: as-is
    ("## Pull requests", "## PR"), // lang: as-is
    (
        "_One draft PR per task below, each based on the task it comes after, or on the default branch. The plan as a whole opens no PR._", // lang: as-is
        "_下面每个任务各开一个草稿 PR：有先后的叠在前一个任务的 PR 上，其余对默认分支。整个计划自己不开 PR。_", // lang: as-is
    ),
    (
        "_One draft PR per task below; in a part marked “a PR per task”, one for each task inside it instead. Each is based on the task it comes after, or on the default branch. The plan as a whole opens no PR._", // lang: as-is
        "_下面每个任务各开一个草稿 PR；标着「每个任务一个 PR」的部分，改成里面每个任务各开一个。有先后的叠在前一个任务的 PR 上，其余对默认分支。整个计划自己不开 PR。_", // lang: as-is
    ),
    (DONE_WHEN.0, DONE_WHEN.1),
    ("_No plan prose yet._", "_还没有计划说明。_"), // lang: as-is
];

/// The heading over the plan's prose as the page shows it.
#[must_use]
pub fn plan_heading() -> &'static str {
    if crate::ui::language::english() {
        LABELS[0].0
    } else {
        LABELS[0].1
    }
}

/// One swapped line: where it starts and how long it is, in the file and on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Swap {
    src: usize,
    src_len: usize,
    shown: usize,
    shown_len: usize,
}

/// PLAN.md as the page shows it, with the swaps to map offsets back and forth.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shown {
    pub text: String,
    swaps: Vec<Swap>,
}

impl Shown {
    /// `**` for the `src_len` bytes at `src`.
    fn bold(&mut self, src: usize, src_len: usize) {
        self.swaps.push(Swap {
            src,
            src_len,
            shown: self.text.len(),
            shown_len: 2,
        });
        self.text.push_str("**");
    }
}

/// The page's text for `md`. Lines inside code fences stay as written.
#[must_use]
pub fn shown(md: &str) -> Shown {
    shown_plain(md, &[])
}

/// As [`shown`], with Markdown escaped inside `plain` (file offsets): task titles, briefs and
/// acceptance are plain words, and `**要**` there must not turn bold and lose its stars (dogfood
/// #638). An escape is a `\` inserted before the mark: a swap of nothing in the file, so the mark
/// keeps its place on both sides.
#[must_use]
pub fn shown_plain(md: &str, plain: &[Range<usize>]) -> Shown {
    let mut out = Shown::default();
    let blocks: Vec<Range<usize>> = plain.iter().flat_map(|r| blocks(md, r)).collect();
    let mut fenced = false;
    let mut nesting = Nesting::default();
    let mut src = 0;
    for raw in md.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\n', '\r']);
        if blocks.iter().any(|b| b.contains(&src)) {
            out.text.push_str(raw);
            src += raw.len();
            continue;
        }
        // A fence a task's own text leaves open is only ticks there, escaped below.
        if line.trim_start().starts_with("```") && !plain.iter().any(|r| r.contains(&src)) {
            fenced = !fenced;
        }
        let deep = (!fenced).then(|| nesting.too_deep(line)).flatten();
        match (!fenced).then(|| swap(line)).flatten() {
            Some(to) => {
                out.swaps.push(Swap {
                    src,
                    src_len: line.len(),
                    shown: out.text.len(),
                    shown_len: to.len(),
                });
                out.text.push_str(&to);
                out.text.push_str(&raw[line.len()..]);
            }
            None if plain.is_empty() && deep.is_none() && !raw.contains("__") => {
                out.text.push_str(raw);
            }
            None => {
                let code = crate::ui::marks::code_spans(line);
                let dash = bullet(line);
                let head =
                    heading(line).filter(|h| plain.iter().any(|r| r.contains(&(src + h.start))));
                let names = if fenced {
                    Vec::new()
                } else {
                    crate::ui::marks::name_marks(line)
                };
                for (i, ch) in raw.char_indices() {
                    let at = src + i;
                    if let Some(h) = &head {
                        if i == h.start || i == h.end {
                            out.bold(at, if i == h.start { h.marks } else { 0 });
                        }
                        if (h.start..h.start + h.marks).contains(&i) {
                            continue;
                        }
                    }
                    let inside = plain.iter().any(|r| r.contains(&at));
                    // A line break inside the text stays a line break (a `\` before it is
                    // Markdown's hard break), so numbered criteria keep one per line (#650).
                    let hard_break = ch == '\n'
                        && inside
                        && !md[..at].ends_with('\n')
                        && md[at + 1..].chars().next().is_some_and(|c| c != '\n')
                        && md[at + 1..]
                            .lines()
                            .next()
                            .is_none_or(|l| bullet(l).is_none());
                    // `code` and "- " bullets are what agents write and nobody means literally.
                    let mark = dash == Some(i) || code.iter().any(|c| c.contains(&i));
                    if (ch.is_ascii_punctuation() && inside && !mark)
                        || names.contains(&i)
                        || deep == Some(i)
                        || hard_break
                    {
                        out.swaps.push(Swap {
                            src: at,
                            src_len: 0,
                            shown: out.text.len(),
                            shown_len: 1,
                        });
                        out.text.push('\\');
                    }
                    out.text.push(ch);
                }
                if let Some(h) = head.filter(|h| h.end == raw.len()) {
                    out.bold(src + h.end, 0);
                }
            }
        }
        src += raw.len();
    }
    out
}

/// The code blocks and tables of a task's own text (`field` of `md`): they are shown as such, not
/// as rows of ticks and bars (exploratory test 12/22). Whole lines only, so nothing leaks into the
/// text around: a fence that is never closed is no block.
fn blocks(md: &str, field: &Range<usize>) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let mut at = field.start;
    for raw in md.get(field.clone()).unwrap_or("").split_inclusive('\n') {
        lines.push((at, raw.trim()));
        at += raw.len();
    }
    let end = |i: usize| lines.get(i).map_or(field.end, |(at, _)| *at);
    let mut out = Vec::new();
    let mut i = 0;
    while let Some((start, line)) = lines.get(i) {
        let next = |from: usize, stop: &dyn Fn(&str) -> bool| {
            (from..lines.len()).find(|n| lines.get(*n).is_some_and(|(_, l)| stop(l)))
        };
        let close = if line.starts_with("```") {
            next(i + 1, &|l| l == "```").map(|n| n + 1)
        } else if line.contains('|') && lines.get(i + 1).is_some_and(|(_, l)| is_rule(l)) {
            Some(next(i + 2, &|l| !l.contains('|')).unwrap_or(lines.len()))
        } else {
            None
        };
        if let Some(n) = close {
            out.push(*start..end(n));
            i = n;
        } else {
            i += 1;
        }
    }
    out
}

/// The `|---|:-:|` line under a table's heads.
fn is_rule(line: &str) -> bool {
    line.contains('|') && line.contains("---") && line.chars().all(|c| "|-: ".contains(c))
}

/// Where a line's `- ` bullet is. A dash alone under a line would make that line a heading.
fn bullet(line: &str) -> Option<usize> {
    let at = line.len() - line.trim_start().len();
    let rest = line[at..].strip_prefix("- ")?;
    (!rest.trim().is_empty()).then_some(at)
}

/// A heading an agent wrote in a task's own text.
struct Heading {
    start: usize,
    /// The bytes of its `### `.
    marks: usize,
    /// Where its words end.
    end: usize,
}

/// The heading `line` is, if it is one. The page shows it bold: "### 怎么运作" stood there as written
/// (real Claude, 12/26), and a real heading would read as one more task.
fn heading(line: &str) -> Option<Heading> {
    let start = line.len() - line.trim_start().len();
    let rest = &line[start..];
    let words = rest.trim_start_matches('#');
    let hashes = rest.len() - words.len();
    let blank = words.len() - words.trim_start_matches(' ').len();
    let end = line.trim_end().len();
    let marks = hashes + blank;
    ((1..=6).contains(&hashes) && blank > 0 && start + marks < end).then_some(Heading {
        start,
        marks,
        end,
    })
}

/// The Chinese for a whole line `plan.get` writes, if it is one. In English the page shows the
/// file's own words, but for one heading.
fn swap(line: &str) -> Option<String> {
    if crate::ui::language::english() {
        return (line == DONE_WHEN.0).then(|| DONE_WHEN.1.to_owned());
    }
    LABELS
        .iter()
        .find(|(from, _)| *from == line)
        .map(|(_, to)| (*to).to_owned())
        .or_else(|| facts(line))
}

/// The italic plan-time facts under each task, `_size M · batch 1 · critical path · draft_` (core
/// `plans.rs`), worded as the plan tree words them. Only a line whose every part is one of those
/// facts is swapped, so prose in italics is left alone.
fn facts(line: &str) -> Option<String> {
    let inner = line.strip_prefix('_')?.strip_suffix('_')?;
    let parts = inner
        .split(" · ")
        .map(|p| {
            let word = |prefix: &str, zh: &str| {
                p.strip_prefix(prefix)
                    .filter(|v| !v.is_empty())
                    .map(|v| format!("{zh}{v}"))
            };
            match p {
                "critical path" => Some("关键路径".to_owned()), // lang: as-is
                "option" => Some("备选方案".to_owned()),        // lang: as-is
                "checked by itself" => Some("单独验收".to_owned()), // lang: as-is
                "draft" => Some("草稿".to_owned()),             // lang: as-is
                _ => word("size ", "大小 ") // lang: as-is
                    .or_else(|| word("model ", "模型 ")) // lang: as-is
                    .or_else(|| word("effort ", "思考力度 ")) // lang: as-is
                    .or_else(|| word("batch ", "批次 ")) // lang: as-is
                    .or_else(|| word("after: ", "排在这些之后：")), // lang: as-is
            }
        })
        .collect::<Option<Vec<_>>>()?;
    Some(format!("_{}_", parts.join(" · ")))
}

impl Shown {
    /// A page offset as a file offset. Inside a swapped label it lands on the label's start or end.
    #[must_use]
    pub fn to_source(&self, at: usize) -> usize {
        map(&self.swaps, at, |s| {
            (s.shown, s.shown_len, s.src, s.src_len)
        })
    }

    /// A file offset as a page offset.
    #[must_use]
    pub fn to_shown(&self, at: usize) -> usize {
        map(&self.swaps, at, |s| {
            (s.src, s.src_len, s.shown, s.shown_len)
        })
    }

    #[must_use]
    pub fn range_to_source(&self, r: &Range<usize>) -> Range<usize> {
        self.to_source(r.start)..self.to_source(r.end)
    }

    #[must_use]
    pub fn range_to_shown(&self, r: &Range<usize>) -> Range<usize> {
        self.to_shown(r.start)..self.to_shown(r.end)
    }
}

/// `side` gives (from start, from len, to start, to len) of a swap.
fn map(swaps: &[Swap], at: usize, side: impl Fn(&Swap) -> (usize, usize, usize, usize)) -> usize {
    // Offsets before the first swap are the same on both sides.
    let (mut from_end, mut to_end) = (0, 0);
    for s in swaps {
        let (from, from_len, to, to_len) = side(s);
        if at < from {
            break;
        }
        if at < from + from_len {
            return if at == from { to } else { to + to_len };
        }
        from_end = from + from_len;
        to_end = to + to_len;
    }
    to_end + (at - from_end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_python_name_in_the_prose_keeps_its_underscores() {
        let md = "改 __main__.py 和 `__init__`\n";
        let s = shown(md);
        assert_eq!(s.text, "改 \\_\\_main\\_\\_.py 和 `__init__`\n");
        let at = md.find("和").unwrap_or_default();
        assert_eq!(s.to_source(s.to_shown(at)), at);
        assert_eq!(&s.text[s.to_shown(at)..][..3], "和");
    }

    #[test]
    fn prose_nested_too_deep_is_text_and_keeps_its_offsets() {
        let md = "> ".repeat(500) + "end\n";
        let s = shown(&md);
        assert_eq!(s.text.len(), md.len() + 1);
        assert_eq!(s.text.find('\\'), Some(64));
        assert_eq!(&s.text[s.to_shown(1000)..], "end\n");
        assert_eq!(s.to_source(s.to_shown(1000)), 1000);
    }

    const MD: &str =
        "# 登录\n\n## Plan\n\n先做后端\n\n## Tasks\n\n### 1 后端\n\n**Done when**\n\n能登录\n";

    #[test]
    fn headings_read_in_chinese_and_the_rest_is_kept() {
        let s = shown(MD);
        assert_eq!(
            s.text,
            "# 登录\n\n## 计划\n\n先做后端\n\n## 任务\n\n### 1 后端\n\n**Acceptance Criteria**\n\n能登录\n"
        );
        assert_eq!(shown("_No plan prose yet._").text, "_还没有计划说明。_");
    }

    #[test]
    fn offsets_round_trip_outside_the_labels() {
        let s = shown(MD);
        for word in ["登录", "先做后端", "1 后端", "能登录"] {
            let src = MD.find(word).unwrap_or_else(|| unreachable!("{word}"));
            let r = src..src + word.len();
            let on_page = s.range_to_shown(&r);
            assert_eq!(&s.text[on_page.clone()], word);
            assert_eq!(s.range_to_source(&on_page), r);
        }
    }

    #[test]
    fn a_selection_inside_a_label_snaps_to_its_edges() {
        let s = shown(MD);
        let at = s.text.find("## 计划").unwrap_or_default();
        let src = MD.find("## Plan").unwrap_or_default();
        assert_eq!(s.to_source(at), src);
        assert_eq!(s.to_source(at + 3), src + "## Plan".len());
    }

    #[test]
    fn a_heading_in_a_brief_is_bold() {
        for md in [
            "先说背景\n### 怎么运作\n每人 *一* 个\n\n## 范围\n",
            "先说背景\n### 怎么运作\n每人 *一* 个\n\n## 范围",
        ] {
            let s = shown_plain(md, std::slice::from_ref(&(0..md.len())));
            assert_eq!(
                s.text.trim_end(),
                "先说背景\\\n**怎么运作**\\\n每人 \\*一\\* 个\n\n**范围**"
            );
            for word in ["背景", "怎么运作", "每人", "范围"] {
                let src = md.find(word).unwrap_or_else(|| unreachable!("{word}"));
                let r = src..src + word.len();
                let on_page = s.range_to_shown(&r);
                // A mark put in right behind it goes along, as before every line break.
                assert!(s.text[on_page.clone()].starts_with(word), "{word}");
                assert_eq!(s.range_to_source(&on_page), r);
            }
        }
        for md in ["#41 先合\n", "####### 七个\n", "### \n"] {
            let s = shown_plain(md, std::slice::from_ref(&(0..md.len())));
            assert!(!s.text.contains("**"), "{}", s.text);
        }
    }

    #[test]
    fn task_facts_read_in_chinese_and_other_italics_stay() {
        let md = "### 1 后端\n\n_size M · model sonnet · batch 1 · critical path · draft_\n\n_after: 前端, 文档_\n\n_要小心_\n";
        let s = shown(md);
        assert_eq!(
            s.text,
            "### 1 后端\n\n_大小 M · 模型 sonnet · 批次 1 · 关键路径 · 草稿_\n\n_排在这些之后：前端, 文档_\n\n_要小心_\n"
        );
        let at = md.find("要小心").unwrap_or_default();
        let r = at..at + "要小心".len();
        assert_eq!(&s.text[s.range_to_shown(&r)], "要小心");
    }

    #[test]
    fn plain_fields_keep_their_marks_and_offsets() {
        let md = "## Plan\n\n**重点**\n\n验收：**粗体** 和 _x_\n";
        let at = md.find("**粗体**").unwrap_or_default();
        let field = at..md.len() - 1;
        let s = shown_plain(md, std::slice::from_ref(&field));
        assert_eq!(
            s.text,
            "## 计划\n\n**重点**\n\n验收：\\*\\*粗体\\*\\* 和 \\_x\\_\n"
        );
        // Every file offset in the field lands on the same character on the page and back.
        for (i, ch) in md[field.clone()].char_indices() {
            let src = field.start + i;
            let page = s.to_shown(src);
            assert_eq!(s.text[page..].chars().next(), Some(ch), "at {src}");
            assert_eq!(s.to_source(page), src);
        }
        let quote = at..at + "**粗体**".len();
        let on_page = s.range_to_shown(&quote);
        assert_eq!(s.range_to_source(&on_page), quote);
    }

    #[test]
    fn line_breaks_in_plain_text_stay_line_breaks() {
        let md = "验收：\n1. 能登录\n2. 能退出\n\n下一段\n";
        let field = 0..md.find("\n\n").unwrap_or_default();
        let s = shown_plain(md, std::slice::from_ref(&field));
        assert_eq!(s.text, "验收：\\\n1\\. 能登录\\\n2\\. 能退出\n\n下一段\n");
        for (i, ch) in md[field.clone()].char_indices() {
            let src = field.start + i;
            assert_eq!(
                s.text[s.to_shown(src)..].chars().next(),
                Some(ch),
                "at {src}"
            );
        }
    }

    #[test]
    fn code_and_bullets_in_plain_text_are_formatted() {
        let md = "x:\n- 跑 `a_b *c*`\n- `odd\n-\n";
        let s = shown_plain(md, std::slice::from_ref(&(0..md.len())));
        assert_eq!(s.text, "x\\:\n- 跑 `a_b *c*`\n- \\`odd\\\n\\-\n");
        let at = md.find("c*").unwrap_or_default();
        assert_eq!(s.to_source(s.to_shown(at)), at);
    }

    #[test]
    fn code_blocks_and_tables_in_plain_text_are_shown_as_such() {
        let block = "| 名 | *n* |\n|---|:-:|\n| a_b | 2 |\n\n```sh\nrm *.log | wc\n```\n";
        let md = format!("看 *这个*：\n\n{block}\n完 _x_\n");
        let s = shown_plain(&md, std::slice::from_ref(&(0..md.len())));
        assert!(s.text.contains(block), "{}", s.text);
        assert!(s.text.ends_with("完 \\_x\\_\n"), "{}", s.text);
        let at = md.find("_x_").unwrap_or_default();
        assert_eq!(s.to_source(s.to_shown(at)), at);
        // Never closed: ticks as written, and the page after it keeps its own look.
        let md = "```\n*a*\n## Plan\n";
        let s = shown_plain(md, std::slice::from_ref(&(0..7)));
        assert_eq!(s.text, "\\`\\`\\`\\\n\\*a\\*\n## 计划\n");
    }

    #[test]
    fn code_fences_and_partial_lines_stay_as_written() {
        let md = "```\n## Plan\n```\n## Plan later\n";
        assert_eq!(shown(md).text, md);
    }
}
