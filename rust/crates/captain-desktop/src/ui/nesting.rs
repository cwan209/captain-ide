//! Quotes and lists nested deeper than anyone writes. The Markdown parser calls itself for each
//! level, on a thread whose stack is 512 KB on a Mac: about 400 levels end the app, and it ends
//! again each time the page is opened (exploratory LD56, 12/23).

/// More levels than anyone writes, and far fewer than the parser can take.
const DEEPEST: usize = 32;

/// Follows a text line by line. Lines of code are not for it.
#[derive(Debug, Default)]
pub struct Nesting {
    /// The columns of the list marks the last item stands in.
    lists: Vec<usize>,
}

impl Nesting {
    /// Where on `line` a `\` makes a mark a letter like any other, when the line nests too deep.
    pub fn too_deep(&mut self, line: &str) -> Option<usize> {
        if is_rule(line) {
            return None;
        }
        let mut quotes = 0;
        let mut rest = line.trim_start();
        loop {
            let at = line.len() - rest.len();
            let (mark, next) = if let Some(next) = rest.strip_prefix('>') {
                quotes += 1;
                (at, next)
            } else {
                let (sign, next) = list_mark(rest)?;
                while self.lists.last().is_some_and(|c| *c >= at) {
                    self.lists.pop();
                }
                self.lists.push(at);
                (at + sign, next)
            };
            if quotes + self.lists.len() > DEEPEST {
                // What follows is text, so this item is in none.
                self.lists.truncate(DEEPEST.saturating_sub(quotes));
                return Some(mark);
            }
            rest = next.trim_start();
        }
    }
}

/// The list mark `rest` starts with: where its sign is (after the number, if it has one), and what
/// follows it.
fn list_mark(rest: &str) -> Option<(usize, &str)> {
    let number = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let signs: &[char] = if number == 0 {
        &['-', '*', '+']
    } else {
        &['.', ')']
    };
    let next = rest[number..].strip_prefix(signs)?;
    next.starts_with([' ', '\t']).then_some((number, next))
}

/// `- - -`, a line across the page.
fn is_rule(line: &str) -> bool {
    ['-', '*'].iter().any(|mark| {
        line.contains(*mark) && line.chars().all(|c| c == *mark || c.is_ascii_whitespace())
    })
}

#[cfg(test)]
mod tests {
    use markdown::{ParseOptions, to_mdast};

    use super::*;

    fn guarded(text: &str) -> String {
        let mut nesting = Nesting::default();
        text.split_inclusive('\n')
            .map(|line| match nesting.too_deep(line) {
                Some(at) => format!("{}\\{}", &line[..at], &line[at..]),
                None => line.to_owned(),
            })
            .collect()
    }

    fn steps(levels: usize) -> String {
        (0..levels).map(|i| "  ".repeat(i) + "- step\n").collect()
    }

    #[test]
    fn no_text_nests_deeper_than_a_small_stack_can_take() {
        let texts = [
            "> ".repeat(3000) + "x",
            ">".repeat(3000),
            "1) ".repeat(3000) + "x",
            "- ".repeat(3000) + "x",
            "> - ".repeat(3000) + "x",
            steps(1000),
            steps(1000).replace('\n', "\n> "),
        ];
        for text in texts {
            let text = guarded(&text);
            std::thread::Builder::new()
                .stack_size(512 * 1024)
                .spawn(move || drop(to_mdast(&text, &ParseOptions::gfm()).unwrap()))
                .unwrap()
                .join()
                .unwrap();
        }
    }

    #[test]
    fn what_people_write_stays_as_it_is() {
        let flat = "- a\n  - b\n".repeat(200);
        let rule = "- ".repeat(60);
        for text in [
            &steps(30),
            &flat,
            &rule,
            ">>>>>>> main",
            "1. a\n10) b",
            "-x",
        ] {
            assert_eq!(&guarded(text), text);
        }
    }

    #[test]
    fn the_first_mark_too_many_becomes_text() {
        let text = "> ".repeat(40);
        let want = "> ".repeat(32) + "\\" + &"> ".repeat(8);
        assert_eq!(guarded(&text), want);
        let text = "1) ".repeat(33) + "x";
        assert_eq!(guarded(&text), "1) ".repeat(32) + "1\\) x");
    }
}
