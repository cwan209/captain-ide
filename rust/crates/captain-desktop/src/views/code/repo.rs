//! The whole repository beside a task's changes (Luke 12/23: light, not an IDE): which
//! files a typed name finds, and a file in full with the task's changes in it. No index and no
//! language server: the daemon lists and reads the files of the task's own version. No GPUI here.

use super::editor_line::hunk_starts;

/// This many found files are listed: past it, typing one more letter beats scrolling.
pub const FOUND_MAX: usize = 200;

/// The files whose path has every word of `typed`, those with it in their name first, then the
/// shorter path. Case does not matter.
#[must_use]
pub fn find<'a>(files: &'a [String], typed: &str) -> Vec<&'a str> {
    let typed = typed.to_lowercase();
    let words: Vec<&str> = typed.split_whitespace().collect();
    let mut found: Vec<(usize, usize, &str)> = files
        .iter()
        .filter_map(|path| {
            let low = path.to_lowercase();
            if !words.iter().all(|w| low.contains(w)) {
                return None;
            }
            let name = low.rsplit('/').next().unwrap_or(&low);
            let last = words.last().copied().unwrap_or_default();
            let rank = if name.starts_with(last) {
                0
            } else if name.contains(last) {
                1
            } else {
                2
            };
            Some((rank, path.len(), path.as_str()))
        })
        .collect();
    found.sort_unstable();
    found.truncate(FOUND_MAX);
    found.into_iter().map(|(_, _, p)| p).collect()
}

/// `content`, the new file in full, as one hunk with the changes of `patch` in it. `None` when the
/// patch does not belong to this content: it was made a moment earlier, or from another commit.
#[must_use]
pub fn whole(content: &str, patch: &str) -> Option<String> {
    let mut lines: Vec<&str> = content.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let mut patch = patch.split('\n').peekable();
    let mut head = String::new();
    while let Some(l) = patch.next_if(|l| !l.starts_with("@@ ")) {
        head.push_str(l);
        head.push('\n');
    }
    patch.peek()?;
    let mut body = String::new();
    let mut add = |sign: char, line: &str| {
        body.push(sign);
        body.push_str(line);
        body.push('\n');
    };
    // The next line of the new file, and how many the old one has so far.
    let (mut at, mut old) = (0, 0);
    for l in patch {
        if let Some(header) = l.strip_prefix("@@ ") {
            let start = hunk_starts(header)?.1 as usize;
            // A hunk with no line on the new side names the line before it.
            let empty = header.split(" @@").next()?.ends_with(",0");
            let start = if empty { start } else { start.checked_sub(1)? };
            for line in lines.get(at..start)? {
                add(' ', line);
                old += 1;
            }
            at = start;
            continue;
        }
        let Some(sign) = l.chars().next() else {
            continue;
        };
        let text = &l[sign.len_utf8()..];
        match sign {
            ' ' | '+' => {
                if *lines.get(at)? != text {
                    return None;
                }
                add(sign, text);
                at += 1;
                old += usize::from(sign == ' ');
            }
            '-' => {
                add('-', text);
                old += 1;
            }
            // "\ No newline at end of file": the numbers say enough.
            '\\' => {}
            _ => return None,
        }
    }
    for line in lines.get(at..)? {
        add(' ', line);
        old += 1;
    }
    let first = |n: usize| usize::from(n > 0);
    let new = lines.len();
    Some(format!(
        "{head}@@ -{},{old} +{},{new} @@\n{body}",
        first(old),
        first(new)
    ))
}

/// `content` as one hunk without changes, to compare with a later [`whole`] of the same file.
#[must_use]
pub fn as_hunk(content: &str) -> String {
    let mut out = String::from("@@ -1 +1 @@\n");
    for line in content.lines() {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(p: &[&str]) -> Vec<String> {
        p.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn a_name_beats_a_folder_and_words_narrow_it_down() {
        let files = paths(&[
            "client/readme.md",
            "src/api/client.rs",
            "src/http_client.rs",
            "tests/client.rs",
        ]);
        assert_eq!(
            find(&files, "CLIENT"),
            [
                "tests/client.rs",
                "src/api/client.rs",
                "src/http_client.rs",
                "client/readme.md"
            ]
        );
        assert_eq!(
            find(&files, "src client.rs"),
            ["src/api/client.rs", "src/http_client.rs"]
        );
        assert!(find(&files, "nothing").is_empty());
    }

    const HEAD: &str = "diff --git a/f b/f\n--- a/f\n+++ b/f\n";

    #[test]
    fn a_file_in_full_has_its_changes_in_place() {
        let new = "1\n2\nnew\nmore\n4\n5\n6\n7\n8\n";
        let patch = format!(
            "{HEAD}@@ -2,3 +2,4 @@ fn x\n 2\n-3\n+new\n+more\n 4\n@@ -7,2 +8,1 @@\n 7\n-gone\n"
        );
        assert_eq!(
            whole(new, &patch).unwrap_or_default(),
            format!("{HEAD}@@ -1,9 +1,9 @@\n 1\n 2\n-3\n+new\n+more\n 4\n 5\n 6\n 7\n-gone\n 8\n")
        );
    }

    #[test]
    fn hunks_with_nothing_on_one_side() {
        // No context (`-U0`): only a deletion after line 2, and an empty file that got a line.
        let gone = format!("{HEAD}@@ -3 +2,0 @@\n-3\n");
        assert_eq!(
            whole("1\n2\n4\n", &gone).unwrap_or_default(),
            format!("{HEAD}@@ -1,4 +1,3 @@\n 1\n 2\n-3\n 4\n")
        );
        let added = format!("{HEAD}@@ -0,0 +1 @@\n+a\n\\ No newline at end of file\n");
        assert_eq!(
            whole("a", &added).unwrap_or_default(),
            format!("{HEAD}@@ -0,0 +1,1 @@\n+a\n")
        );
    }

    #[test]
    fn a_patch_of_another_version_is_not_mixed_in() {
        let patch = format!("{HEAD}@@ -1,2 +1,2 @@\n a\n-b\n+c\n");
        assert_eq!(whole("a\nd\n", &patch), None);
        assert_eq!(whole("a\n", &patch), None);
        assert_eq!(whole("a\n", HEAD), None);
    }
}
