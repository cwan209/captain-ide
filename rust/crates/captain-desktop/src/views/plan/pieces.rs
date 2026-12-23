//! PLAN.md cut into the pieces the page draws one by one. As one text, a plan of 77,000 characters
//! was laid out whole on every scroll step, 0.8 to 1.8 seconds each (L24, 12/22); cut up, only the
//! pieces on screen are. Each piece keeps its place in the file, so comments still anchor there.

use std::ops::Range;

/// A stretch without headings is cut at paragraphs once it is this long.
const LONG: usize = 3000;

/// `md` cut before every heading, and at paragraphs where a section runs on. The pieces cover all
/// of it, in order.
#[must_use]
pub fn cut(md: &str) -> Vec<Range<usize>> {
    if refers(md) {
        return whole(md);
    }
    let mut out = Vec::new();
    let mut fence: Option<&str> = None;
    let (mut from, mut at) = (0, 0);
    let mut blank = false;
    for raw in md.split_inclusive('\n') {
        let line = raw.trim_end();
        let inner = line.trim_start();
        let mark = &inner[..inner.len() - inner.trim_start_matches(['`', '~']).len()];
        match fence {
            // Closed by the same mark, at least as long, alone on its line.
            Some(open) if mark.starts_with(open) && mark == inner => fence = None,
            Some(_) => {}
            None if mark.len() >= 3 => {
                if blank && at - from > LONG && line.len() == inner.len() {
                    out.push(from..at);
                    from = at;
                }
                fence = Some(mark);
            }
            None => {
                let starts = heading(line) || (blank && at - from > LONG && paragraph(line));
                if starts && at > from {
                    out.push(from..at);
                    from = at;
                }
            }
        }
        blank = fence.is_none() && line.is_empty();
        at += raw.len();
    }
    if at > from {
        out.push(from..at);
    }
    out
}

fn whole(md: &str) -> Vec<Range<usize>> {
    if md.is_empty() {
        Vec::new()
    } else {
        std::iter::once(0..md.len()).collect()
    }
}

/// A link or footnote defined on a line of its own is used from anywhere in the text.
fn refers(md: &str) -> bool {
    md.lines()
        .any(|l| l.trim_start().starts_with('[') && l.contains("]:"))
}

fn heading(line: &str) -> bool {
    let marks = line.len() - line.trim_start_matches('#').len();
    (1..=6).contains(&marks) && line[marks..].starts_with(' ')
}

/// A line at the margin that starts a block of its own: not a list item, which would start a new
/// list with a new count, nor what belongs to one.
fn paragraph(line: &str) -> bool {
    let item = line.trim_start_matches(|c: char| c.is_ascii_digit());
    let numbered = item.len() < line.len() && item.starts_with(['.', ')']);
    !line.is_empty() && !numbered && !line.starts_with([' ', '\t', '-', '*', '+', '>', '|', '<'])
}

/// `pieces` without what is in `gone` (the folded brief); nothing empty is left.
#[must_use]
pub fn without(md: &str, pieces: Vec<Range<usize>>, gone: &Range<usize>) -> Vec<Range<usize>> {
    pieces
        .into_iter()
        .flat_map(|p| [p.start..p.end.min(gone.start), p.start.max(gone.end)..p.end])
        .filter(|r| r.start < r.end && md.get(r.clone()).is_some_and(|t| !t.trim().is_empty()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(md: &str) -> Vec<&str> {
        let all = cut(md);
        assert_eq!(all.first().map_or(0, |r| r.start), 0);
        assert_eq!(all.last().map_or(0, |r| r.end), md.len());
        assert!(all.windows(2).all(|w| w[0].end == w[1].start));
        all.into_iter().map(|r| &md[r]).collect()
    }

    #[test]
    fn a_plan_is_cut_at_headings_but_not_inside_code() {
        assert_eq!(
            texts("# 甲\n\n字\n\n## 乙\n\n```sh\n# not a heading\n```\n\n#tag\n### 丙\n"),
            [
                "# 甲\n\n字\n\n",
                "## 乙\n\n```sh\n# not a heading\n```\n\n#tag\n",
                "### 丙\n"
            ]
        );
        assert!(cut("").is_empty());
    }

    #[test]
    fn a_longer_fence_is_not_closed_by_a_shorter_one() {
        let md = "````\n```\n# x\n```\n````\n# y\n";
        assert_eq!(texts(md).len(), 2);
    }

    #[test]
    fn a_long_section_is_cut_at_paragraphs_and_never_inside_a_list() {
        let words = "字".repeat(LONG / 3 + 1);
        let md = format!("{words}\n\n- 一\n\n- 二\n\n1. 三\n\n尾\n\n尾二\n");
        assert_eq!(texts(&md).len(), 2);
        assert_eq!(texts(&md)[1], "尾\n\n尾二\n");
    }

    #[test]
    fn text_with_reference_links_stays_whole() {
        assert_eq!(texts("# a [x]\n\n# b\n\n[x]: https://e.com\n").len(), 1);
    }

    #[test]
    fn the_folded_part_goes_and_the_rest_keeps_its_place() {
        let md = "# 题\n\n说明\n\n## 计划\n\n做\n";
        let gone = md.find("\n\n说明").unwrap_or(0)..md.find("## 计").unwrap_or(0);
        let left = without(md, cut(md), &gone);
        let left: Vec<&str> = left.into_iter().map(|r| &md[r]).collect();
        assert_eq!(left, ["# 题", "## 计划\n\n做\n"]);
    }
}
