//! The only place a page gets a colour from. Luke's rules: red means "went wrong" and amber "waits
//! for you" (12/24: a plan to approve looked like a failure), green means "succeeded", light blue
//! "being worked on" (12/22); everything else is greyscale plus shape. Pages
//! name what a colour means (`Tone::NeedsYou`), never the colour, and a test below fails the build
//! when `src/views/**` or `src/app/**` writes a colour by hand.

/// What a colour means. Map to pixels with [`Tone::hsla`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tone {
    /// It went wrong and the person must look at it. Red.
    NeedsYou,
    /// Waits for an ordinary answer from the person: a plan to approve, a question, a permission.
    /// Amber.
    Waiting,
    /// Done and verified. Green.
    Success,
    /// Being worked on right now: running, being checked, its plan being written. Light blue.
    /// Also marks a setting changed from its default.
    Running,
    /// Body text.
    Text,
    /// Secondary text: meta, timestamps, hints.
    Muted,
    /// Lines between areas.
    Border,
    /// The window behind everything.
    Background,
    /// Cards, bars, the sidebar: one step off the background.
    Surface,
    /// Hover and the selected row: a grey, so it never reads as a status.
    Selected,
    /// Keyboard focus ring and text selection.
    Focus,
    /// An added line in a diff: a green tint. The one exception to green = success (Luke 12/20:
    /// diffs stay red/green, as everywhere else); only as a line background, never on text.
    DiffAdd,
    /// A removed line in a diff: a red tint, the same exception.
    DiffDelete,
    /// Partly passed, over budget, worth a look but not waiting on the person. Amber.
    Caution,
    /// Categories in a chart or timeline (LLM / tool / sub-agent / waiting / Captain / idle):
    /// six hues, none red or green, `Series(n % 6)`.
    Series(u8),
    /// One part of a plan, wherever it is named (Luke picked it 12/24): none of these is a status
    /// colour. `Part(n % 4)`.
    Part(u8),
}

impl Tone {
    /// The tones that carry a status; everything else is neutral.
    #[must_use]
    pub const fn is_status(self) -> bool {
        matches!(
            self,
            Self::NeedsYou | Self::Waiting | Self::Success | Self::Running
        )
    }
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod paint {
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::{App, Hsla, rgb};

    use super::Tone;

    impl Tone {
        /// The colour for this meaning in the current theme (light or dark).
        #[must_use]
        pub fn hsla(self, cx: &App) -> Hsla {
            let t = cx.theme();
            match self {
                Self::NeedsYou => t.danger,
                // The theme's amber is too pale to read on white.
                Self::Waiting if t.is_dark() => rgb(0x00ec_b04a).into(),
                Self::Waiting => rgb(0x0096_5a00).into(),
                Self::Success => t.success,
                // The prototype's own: the theme's light blue is too pale to read on white.
                Self::Running if t.is_dark() => rgb(0x007c_c7ee).into(),
                Self::Running => rgb(0x000a_6a99).into(),
                Self::Text => t.foreground,
                Self::Muted => t.muted_foreground,
                Self::Border => t.border,
                Self::Background => t.background,
                Self::Surface => t.secondary,
                Self::Selected => t.foreground.opacity(0.08),
                Self::Focus => t.ring,
                Self::DiffAdd => t.success.opacity(0.18),
                Self::DiffDelete => t.danger.opacity(0.18),
                Self::Caution => t.warning,
                Self::Series(n) => match n % 6 {
                    0 => t.blue,
                    1 => t.cyan,
                    2 => t.magenta,
                    3 => t.yellow,
                    4 => t.blue_light,
                    _ => t.muted_foreground,
                },
                Self::Part(n) => rgb(match (n % 4, t.is_dark()) {
                    (0, true) => 0x00b7_a1ff,
                    (1, true) => 0x004f_d1c0,
                    (2, true) => 0x00f2_91cf,
                    (_, true) => 0x00d8_b08c,
                    (0, false) => 0x006a_45dc,
                    (1, false) => 0x000a_756b,
                    (2, false) => 0x00ab_2b7a,
                    (_, false) => 0x007d_4e1e,
                })
                .into(),
            }
        }
    }
}

/// Text that picks a colour without going through [`Tone`]. `.danger`/`.success` catch gpui-kit's
/// red/green button and theme variants; the rest catch literal colours.
const FORBIDDEN: [&str; 12] = [
    "rgb(",
    "rgba(",
    "hsla(",
    "hsl(",
    "Hsla {",
    ".danger",
    ".success",
    ".red",
    ".green",
    "chart_bullish",
    "chart_bearish",
    "opaque_grey(",
];

/// `(line number, pattern)` for every forbidden colour in `source`. A pattern counts only where
/// the next character ends the name, so `.redraw` or `.greenlight_ok` is fine.
#[must_use]
pub fn colour_violations(source: &str) -> Vec<(usize, &'static str)> {
    let mut out = Vec::new();
    for (i, line) in source.lines().enumerate() {
        let code = line.split("//").next().unwrap_or("");
        for pat in FORBIDDEN {
            let mut from = 0;
            while let Some(at) = code[from..].find(pat).map(|a| a + from) {
                let after = code[at + pat.len()..].chars().next();
                let before = code[..at].chars().next_back();
                let ident = |c: char| c.is_alphanumeric() || c == '_';
                let ends_name =
                    !pat.ends_with(|c: char| c.is_alphanumeric()) || !after.is_some_and(ident);
                // `Tone::Muted.hsla(cx)` is the way in; a bare `hsla(…)` is a literal.
                let starts_name =
                    pat.starts_with('.') || !before.is_some_and(|c| ident(c) || c == '.');
                if ends_name && starts_name {
                    out.push((i + 1, pat));
                    break;
                }
                from = at + pat.len();
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                rust_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    #[test]
    fn pages_and_frame_take_colours_from_tone_only() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src.join("views"), &mut files);
        rust_files(&src.join("app"), &mut files);
        let mut bad = Vec::new();
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap_or_default();
            for (line, pat) in colour_violations(&text) {
                bad.push(format!("{}:{line}: `{pat}`", f.display()));
            }
        }
        assert!(
            bad.is_empty(),
            "colours must come from ui::tone::Tone (red = went wrong, amber = waits for the person, green = success):\n{}",
            bad.join("\n")
        );
    }

    #[test]
    fn scanner_catches_literals_and_variants_but_not_lookalikes() {
        let src = "div().bg(rgb(0xff0000))\nButton::new(\"x\").danger()\ncx.theme().green\n\
                   window.redraw(); // rgb( in a comment is fine\nlet greenish = 1;\n\
                   Tone::Muted.hsla(cx)\ngpui::rgb(0x111111)";
        let hits: Vec<_> = colour_violations(src).into_iter().map(|h| h.0).collect();
        // Line 7: a path-qualified literal is still a literal.
        assert_eq!(hits, [1, 2, 3, 7]);
        assert!(Tone::NeedsYou.is_status() && !Tone::DiffDelete.is_status());
    }
}
