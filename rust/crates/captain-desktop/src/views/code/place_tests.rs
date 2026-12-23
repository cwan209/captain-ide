use super::*;

const PATCH: &str =
    "--- a/f\n+++ b/f\n@@ -1,4 +1,5 @@\n a\n-b\n+B\n+x\n c\n d\n@@ -20,2 +21,3 @@\n p\n+x\n q\n";

fn at(side: Side, line: u32, end_line: u32) -> Spot {
    Spot {
        path: "f".into(),
        side,
        line,
        end_line,
    }
}

#[test]
fn a_comment_quotes_its_side_and_finds_its_lines_after_they_move() {
    assert_eq!(quote(PATCH, &at(Side::New, 2, 3)), "B\nx");
    assert_eq!(quote(PATCH, &at(Side::Old, 2, 3)), "b\nc");
    assert_eq!(
        place(PATCH, &at(Side::New, 2, 3), "B\nx", &Near::default()),
        Some(3)
    );
    // Written when the lines were elsewhere; the nearest of two equal ones wins.
    assert_eq!(
        place(PATCH, &at(Side::New, 5, 5), "x", &Near::default()),
        Some(3)
    );
    assert_eq!(
        place(PATCH, &at(Side::New, 30, 30), "x", &Near::default()),
        Some(22)
    );
    // Changed, on the other side, or only equal across a hunk border.
    assert_eq!(
        place(PATCH, &at(Side::New, 2, 2), "b", &Near::default()),
        None
    );
    assert_eq!(
        place(PATCH, &at(Side::New, 5, 6), "d\np", &Near::default()),
        None
    );
    assert_eq!(place("", &at(Side::New, 1, 1), "a", &Near::default()), None);
    // An empty line is a line.
    let blank = "@@ -1,1 +1,2 @@\n a\n+\n";
    assert_eq!(
        place(blank, &at(Side::New, 2, 2), "", &Near::default()),
        Some(2)
    );
}

/// A new file with these lines.
fn new_file(text: &str) -> String {
    let n = text.lines().count();
    let body: String = text.lines().flat_map(|l| ["+", l, "\n"]).collect();
    format!("--- /dev/null\n+++ b/f\n@@ -0,0 +1,{n} @@\n{body}")
}

/// Where a comment on line `line` of `before` is in `after`.
fn moved(before: &str, line: u32, after: &str) -> Option<u32> {
    let (old, spot) = (new_file(before), at(Side::New, line, line));
    let q = quote(&old, &spot);
    let near = near(&old, &spot, &q);
    assert_eq!(place(&old, &spot, &q, &near), Some(line), "{near:?}");
    place(&new_file(after), &spot, &q, &near)
}

const A: &str = "def a():\n    x = 1\n    return x\n\n";
const B: &str = "def b():\n    x = 1\n    return x\n\n";
const C: &str = "def c():\n    x = 1\n    return x\n";

/// P66: the comment jumped to the same line of another function.
#[test]
fn a_deleted_line_is_not_taken_for_its_twin() {
    let all = format!("{A}{B}{C}");
    let without = format!("{A}{C}");
    for line in [6, 7] {
        assert_eq!(moved(&all, line, &without), None, "line {line}");
    }
    // Still there, further down.
    let more = format!("import os\n\n{all}");
    for line in [2, 3, 6, 7, 10, 11] {
        assert_eq!(moved(&all, line, &more), Some(line + 2), "line {line}");
    }
}

#[test]
fn a_twin_added_later_does_not_take_the_comment() {
    assert_eq!(moved(B, 2, &format!("{A}{B}")), Some(6));
    let changed = B.replace("x = 1", "x = 2");
    assert_eq!(moved(B, 2, &format!("{A}{changed}")), None);
    assert_eq!(moved(B, 2, &format!("{changed}{A}")), None);
}

#[test]
fn changed_neighbours_do_not_lose_the_comment() {
    assert_eq!(moved("a\nb\nc\n", 2, "a\nif x:\nb\nc\n"), Some(3));
    assert_eq!(moved("a\nb\nc\n", 2, "a\nb\n\nd\n"), Some(2));
    assert_eq!(moved("a\nb\nc\n", 2, "A\nb\nc\n"), Some(2));
    assert_eq!(moved("a\nb\nc\n", 2, "x\nb\ny\n"), Some(2));
    assert_eq!(moved("b\nc\n\nd\n", 1, "x\nb\nc\n\nd\n"), Some(2));
    assert_eq!(moved("b\n", 1, "x\nb\n"), Some(2), "a file of one line");
}

/// Mac mini 12/23, with a real agent: both lines were untouched, yet their comments left them.
#[test]
fn lines_added_above_in_the_same_function_do_not_lose_the_comment() {
    let hello = "def hello(name):\n    text = name.strip()\n    return f\"Hello, {text}!\"\n\n";
    let bye = "def bye(name):\n    text = name.strip()\n    return f\"Bye, {text}!\"\n\n";
    let shout = "def shout(name):\n    return name.upper()\n";
    let before = format!("{hello}{bye}{shout}");
    let guard = "    if not name:\n        return \"Hello, stranger!\"\n";
    let guarded = |f: &str| f.replacen(":\n", &format!(":\n{guard}"), 1);
    // The last line of the file, with two new ones above it.
    assert_eq!(
        moved(&before, 10, &format!("{hello}{bye}{}", guarded(shout))),
        Some(12)
    );
    // A repeated line whose function got new lines, and whose twin was deleted.
    let after = format!("{}{}", guarded(hello), guarded(shout));
    assert_eq!(moved(&before, 2, &after), Some(4));
    // The twin's own comment has no place any more.
    assert_eq!(moved(&before, 6, &after), None);
    // Only the line itself deleted: not the one of the next function either.
    let cut = bye.replace("    text = name.strip()\n", "");
    assert_eq!(moved(&before, 6, &format!("{hello}{cut}{shout}")), None);
    assert_eq!(
        moved(&format!("{bye}{hello}"), 2, &format!("{cut}{hello}")),
        None
    );
}

#[test]
fn a_nearer_copy_with_other_lines_around_does_not_take_the_comment() {
    let before = "use x;\nlet a = parsed\n    .methods\n    .keys();\n";
    let copy = "let a = parsed\n    .methods\n    .values();\n\n";
    assert_eq!(moved(before, 3, &format!("{copy}{before}")), Some(7));
    // The lines above are the same in one place only.
    let before = "fn f() {\n  a();\n  x();\n}\nfn g() {\n  a();\n  x();\n}\n";
    let more = before.replacen("  a();\n", "  a();\n  b();\n  x();\n  c();\n", 1);
    assert_eq!(moved(before, 7, &more), Some(10));
}
