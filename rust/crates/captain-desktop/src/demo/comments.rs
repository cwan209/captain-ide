//! Inline plan comments anchored to the Markdown source, independent of any UI.
//!
//! A comment keeps the byte range of PLAN.md it was made on and the quoted source text. When the
//! plan is regenerated, the range is found again by its quote (the occurrence nearest the old
//! place), so comments survive edits elsewhere in the file; one whose quote is gone is orphaned
//! rather than moved onto unrelated text.
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comment {
    pub id: u32,
    /// Byte range in the current source; `None` once the quoted text is gone.
    pub range: Option<Range<usize>>,
    pub quote: String,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommentError {
    EmptySelection,
    EmptyBody,
    OutOfBounds,
}

impl std::fmt::Display for CommentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::EmptySelection => "select some plan text first",
            Self::EmptyBody => "the comment is empty",
            Self::OutOfBounds => "the selection is not in the plan text",
        })
    }
}

impl std::error::Error for CommentError {}

#[derive(Clone, Debug, Default)]
pub struct CommentBook {
    source: String,
    comments: Vec<Comment>,
    next_id: u32,
}

impl CommentBook {
    #[must_use]
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            comments: Vec::new(),
            next_id: 1,
        }
    }

    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    #[must_use]
    pub fn comments(&self) -> &[Comment] {
        &self.comments
    }

    /// Adds a comment on `range` of the source. Surrounding whitespace is trimmed off the range so
    /// a sloppy drag still anchors on words.
    pub fn add(&mut self, range: Range<usize>, body: &str) -> Result<&Comment, CommentError> {
        let body = body.trim();
        if body.is_empty() {
            return Err(CommentError::EmptyBody);
        }
        let quote = self
            .source
            .get(range.clone())
            .ok_or(CommentError::OutOfBounds)?;
        let start = range.start + (quote.len() - quote.trim_start().len());
        let quote = quote.trim();
        if quote.is_empty() {
            return Err(CommentError::EmptySelection);
        }
        let range = start..start + quote.len();
        let comment = Comment {
            id: self.next_id,
            range: Some(range),
            quote: quote.to_owned(),
            body: body.to_owned(),
        };
        self.next_id += 1;
        self.comments.push(comment);
        let added = self.comments.len() - 1;
        Ok(&self.comments[added])
    }

    /// Ranges of every anchored comment, in source order.
    #[must_use]
    pub fn anchored_ranges(&self) -> Vec<Range<usize>> {
        let mut ranges: Vec<_> = self
            .comments
            .iter()
            .filter_map(|c| c.range.clone())
            .collect();
        ranges.sort_by_key(|r| r.start);
        ranges
    }

    /// Replaces the source and re-anchors every comment by its quote. Returns the ids that lost
    /// their anchor.
    pub fn set_source(&mut self, source: impl Into<String>) -> Vec<u32> {
        self.source = source.into();
        let mut orphaned = Vec::new();
        for comment in &mut self.comments {
            let near = comment.range.as_ref().map_or(0, |r| r.start);
            comment.range = nearest(&self.source, &comment.quote, near);
            if comment.range.is_none() {
                orphaned.push(comment.id);
            }
        }
        orphaned
    }
}

fn nearest(source: &str, quote: &str, near: usize) -> Option<Range<usize>> {
    source
        .match_indices(quote)
        .map(|(at, _)| at)
        .min_by_key(|at| at.abs_diff(near))
        .map(|at| at..at + quote.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN: &str = "# Plan\n\n- Add **retry** to fetch\n- Add retry to upload\n";

    fn find(hay: &str, needle: &str) -> Range<usize> {
        let at = hay.find(needle).unwrap();
        at..at + needle.len()
    }

    #[test]
    fn add_trims_whitespace_and_keeps_the_quote() {
        let mut book = CommentBook::new(PLAN);
        let start = PLAN.find("**retry**").unwrap() - 1;
        let c = book.add(start..start + 10, "  why only fetch?  ").unwrap();
        assert_eq!(c.quote, "**retry**");
        assert_eq!(c.body, "why only fetch?");
        assert_eq!(c.range, Some(find(PLAN, "**retry**")));
    }

    #[test]
    fn add_rejects_empty_selection_body_and_bad_ranges() {
        let mut book = CommentBook::new(PLAN);
        assert_eq!(book.add(6..8, "x"), Err(CommentError::EmptySelection));
        assert_eq!(book.add(0..5, " "), Err(CommentError::EmptyBody));
        assert_eq!(book.add(0..999, "x"), Err(CommentError::OutOfBounds));
        // Not a char boundary inside a multibyte character.
        let mut cjk = CommentBook::new("计划");
        assert_eq!(cjk.add(0..1, "x"), Err(CommentError::OutOfBounds));
        assert!(cjk.add(0..3, "x").is_ok());
    }

    #[test]
    fn edits_elsewhere_move_the_anchor_with_its_text() {
        let mut book = CommentBook::new(PLAN);
        book.add(find(PLAN, "retry to upload"), "and download?")
            .unwrap();
        let edited = format!("# Plan\n\nIntro line.\n{}", &PLAN[8..]);
        assert!(book.set_source(edited.clone()).is_empty());
        let range = book.comments()[0].range.clone().unwrap();
        assert_eq!(&edited[range], "retry to upload");
    }

    #[test]
    fn a_repeated_quote_stays_on_the_nearest_occurrence() {
        let mut book = CommentBook::new(PLAN);
        let second = PLAN.rfind("retry").unwrap();
        book.add(second..second + 5, "this one").unwrap();
        let edited = format!("x{PLAN}");
        book.set_source(edited.clone());
        assert_eq!(book.comments()[0].range, Some(second + 1..second + 6));
    }

    #[test]
    fn a_deleted_quote_orphans_the_comment() {
        let mut book = CommentBook::new(PLAN);
        book.add(find(PLAN, "upload"), "?").unwrap();
        let id = book.comments()[0].id;
        assert_eq!(
            book.set_source("# Plan\n\n- Add retry to fetch\n"),
            vec![id]
        );
        assert_eq!(book.comments()[0].range, None);
        assert!(book.anchored_ranges().is_empty());
    }
}
