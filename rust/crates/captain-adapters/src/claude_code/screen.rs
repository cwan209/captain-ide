//! Screen reading for the pty fallback. Wrong answers are asymmetric: a false "at prompt" can type
//! into a permission or trust dialog and approve something, a false "not at prompt" only raises an
//! ask. So every check leans towards "no".

use std::sync::LazyLock;

use regex::Regex;

use crate::types::ScreenProbe;

/// Text that means a dialog or selector is open, whatever else the screen shows.
static DIALOG: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"(?i)do you want to",
        r"(?i)trust (the files in )?this folder",
        r"(?i)\bno, exit\b",
        r"(?im)^\s*[❯>]?\s*\d\.\s+(yes|no)\b",
        r"(?i)esc to cancel",
        r"(?i)enter to (confirm|select)",
    ]
    .iter()
    .filter_map(|p| Regex::new(p).ok())
    .collect()
});

static TRUST: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)trust (the files in )?this folder").ok());

/// Claude Code's "LSP plugin recommendation" dialog (title and its "Not now" choice): it opens
/// after an edit when a language server is installed but its plugin isn't, and holds the prompt
/// until answered or 30 s pass (#684).
static LSP_SUGGESTION: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [r"(?i)lsp plugin recommendation", r"(?i)\bnot now\b"]
        .iter()
        .filter_map(|p| Regex::new(p).ok())
        .collect()
});

/// Esc answers it "Not now": installs nothing and changes no setting of the person's.
#[must_use]
pub fn popup_dismiss_keys(screen: &ScreenProbe) -> Option<&'static str> {
    let text = screen.lines.join("\n");
    (LSP_SUGGESTION.len() == 2 && LSP_SUGGESTION.iter().all(|re| re.is_match(&text)))
        .then_some("\u{1b}")
}

/// The prompt marker, optionally inside a box border, with nothing typed before the cursor.
static EMPTY_PROMPT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\s*[│|]?\s*[>❯]\s?$").ok());

pub(super) fn dialog_in(lines: &[String]) -> bool {
    let text = lines.join("\n");
    // A pattern that failed to compile counts as a dialog: lean towards "no".
    DIALOG.len() < 6 || DIALOG.iter().any(|re| re.is_match(&text))
}

/// Claude draws a dialog in place of its input box, so with the cursor in that box (a rule line
/// right above and right below it) the lines above the box are the transcript: an agent's own
/// "Do you want to…?" there is no dialog (Mac mini 12/21: the person's next message took the
/// peer inbox). Without that box the whole screen counts.
fn live_lines(screen: &ScreenProbe) -> &[String] {
    let row = screen.cursor.row;
    let rule = |r: usize| screen.lines.get(r).is_some_and(|l| is_rule(l));
    if row > 0 && rule(row - 1) && rule(row + 1) {
        &screen.lines[row - 1..]
    } else {
        &screen.lines
    }
}

pub(super) fn is_rule(line: &str) -> bool {
    let t = line.trim();
    t.chars().count() >= 10 && t.chars().all(|c| c == '─')
}

#[must_use]
pub fn is_trust_dialog(screen: &ScreenProbe) -> bool {
    TRUST
        .as_ref()
        .is_some_and(|re| re.is_match(&screen.lines.join("\n")))
}

/// The questions about a repository's own files that Claude Code (2.1.357) asks before it starts: no
/// hook runs until the person answers. Matched as the dialog's heading, a line of its own.
static START_QUESTION: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"^(New MCP server found in this project: .+|\d+ new MCP servers found in this project|Allow external CLAUDE\.md file imports\?)$").ok()
});

/// What such a dialog asks, or what it says of a settings file it cannot read.
#[must_use]
pub fn start_dialog(screen: &ScreenProbe) -> Option<String> {
    // The question comes first; its choices are drawn in the same write or the next.
    let choices = |l: &String| l.to_lowercase().contains("esc to reject");
    if !dialog_in(&screen.lines) && !screen.lines.iter().any(choices) {
        return None;
    }
    let mut lines = screen.lines.iter().map(|l| l.trim());
    while let Some(line) = lines.next() {
        if START_QUESTION.as_ref().is_some_and(|re| re.is_match(line)) {
            return Some(line.to_owned());
        }
        // An older Claude warns of a hook it does not know, also in the settings Captain gives it.
        if line == "Settings Error" || line == "Settings Warning" {
            let said: Vec<&str> = lines
                .filter(|l| !l.is_empty())
                .take_while(|l| l.starts_with(['/', '├', '└']))
                .map(|l| l.trim_start_matches(['├', '└', ' ']))
                .collect();
            let said = said.join(" ");
            let said = said.split(" Valid events:").next().unwrap_or_default();
            return Some(format!("{line}: {said}"));
        }
    }
    None
}

/// At an empty input prompt: the cursor's line holds only the prompt marker before the cursor
/// (placeholder hints after it are fine) and no dialog is open (see [`live_lines`]).
#[must_use]
pub fn is_at_input_prompt(screen: &ScreenProbe) -> bool {
    if dialog_in(live_lines(screen)) {
        return false;
    }
    let Some(line) = screen.lines.get(screen.cursor.row) else {
        return false;
    };
    let before = crate::text::js_prefix(line, screen.cursor.col);
    EMPTY_PROMPT.as_ref().is_some_and(|re| re.is_match(before))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Cursor;

    fn probe(lines: &[&str], row: usize, col: usize) -> ScreenProbe {
        ScreenProbe {
            lines: lines.iter().map(|s| (*s).to_owned()).collect(),
            cursor: Cursor { row, col },
            cols: 80,
            rows: 24,
        }
    }

    #[test]
    fn prompt_and_dialogs() {
        assert!(is_at_input_prompt(&probe(&["", "│ > Try \"x\""], 1, 4)));
        assert!(!is_at_input_prompt(&probe(&["│ > hello"], 0, 9)));
        assert!(!is_at_input_prompt(&probe(
            &["Do you want to proceed?", "❯ 1. Yes", "> "],
            2,
            2
        )));
        let lsp = probe(
            &[
                "LSP plugin recommendation",
                "Install rust-analyzer-lsp@claude-plugins-official?",
                "❯ 1. Yes, install",
                "  2. Not now",
            ],
            3,
            0,
        );
        assert_eq!(popup_dismiss_keys(&lsp), Some("\u{1b}"));
        // Only that dialog: a permission question is the person's, never closed for them.
        assert_eq!(
            popup_dismiss_keys(&probe(
                &["Do you want to proceed?", "❯ 1. Yes", "  2. No"],
                1,
                0
            )),
            None
        );
        // An agent's own question above the input box is transcript, not a dialog.
        let rule = "─".repeat(40);
        let asked = [
            "⏺ Do you want to continue with the plan?",
            "  1. Yes, go ahead",
            "",
            rule.as_str(),
            "❯ ",
            rule.as_str(),
            "  ⏵⏵ auto mode on",
        ];
        assert!(is_at_input_prompt(&probe(&asked, 4, 2)));
        // Below the box's top rule it still counts, and without the box the whole screen does.
        let mut below = asked;
        below[6] = "esc to cancel";
        assert!(!is_at_input_prompt(&probe(&below, 4, 2)));
        assert!(!is_at_input_prompt(&probe(&asked[..5], 4, 2)));
        assert!(is_trust_dialog(&probe(
            &["Do you trust the files in this folder?"],
            0,
            0
        )));
    }

    /// As Claude Code 2.1.357 draws them.
    #[test]
    fn what_claude_asks_before_it_starts() {
        let asks = |lines: &[&str]| start_dialog(&probe(lines, 0, 0));
        let servers = [
            "  2 new MCP servers found in this project",
            "  Select any you wish to enable.",
            "  ❯ [✔] db",
            "  Space to select · Esc to reject all",
        ];
        assert_eq!(
            asks(&servers).as_deref(),
            Some("2 new MCP servers found in this project")
        );
        // Half drawn, or words in a brief: not yet a question.
        assert_eq!(asks(&servers[..2]), None);
        let imports = ["Allow external CLAUDE.md file imports?", "Enter to confirm"];
        assert_eq!(asks(&imports).as_deref(), Some(imports[0]));
        let broken = [
            " Settings Error",
            "",
            " /w/.claude/settings.json",
            "  ├ hooks: \"hooks\" must be an object",
            "  └ permissions: Expected object",
            " Files with errors are skipped entirely",
            " ❯ 1. Fix with Claude",
            " Enter to confirm · Esc to cancel",
        ];
        assert_eq!(
            asks(&broken).as_deref(),
            Some(
                "Settings Error: /w/.claude/settings.json hooks: \"hooks\" must be an object permissions: Expected object"
            )
        );
        let unknown = [
            "  Settings Warning",
            "  /h/runs/r_1/claude-settings.json",
            "  └ hooks.Interrupt: Unknown hook event \"Interrupt\" was ignored. Valid events: PreToolUse,",
            "    PostToolUseFailure",
            "  Enter to confirm · Esc to cancel",
        ];
        assert_eq!(
            asks(&unknown).as_deref(),
            Some(
                "Settings Warning: /h/runs/r_1/claude-settings.json hooks.Interrupt: Unknown hook event \"Interrupt\" was ignored."
            )
        );
        assert_eq!(asks(&["Welcome", "Enter to confirm"]), None);
    }
}
