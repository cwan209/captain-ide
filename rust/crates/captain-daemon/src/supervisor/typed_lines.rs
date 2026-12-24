//! The lines the person submits in a taken-over terminal, rebuilt from their keystrokes. Claude's
//! own prompt hook was the first source (#310), but it fires late for input typed during a turn
//! (dogfood #343: logged only at hand-back, after the verifier had started) and also fires for
//! every prompt the daemon types itself (#344: run briefs and `[captain]` news logged as the
//! person's). Keys reach the pty here only from a person, so this sees nothing else.
//!
//! The rebuild is plain line editing: characters, backspace, Ctrl-U/W/C, bracketed paste and
//! Alt-Enter newlines. Cursor movement inside the line is ignored, so an edit made with the arrow
//! keys can come out slightly off; the note is a record of what was said, not a replay.

const MAX_CHARS: usize = 8_000;
const PASTE_END: &[u8] = b"\x1b[201~";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Mode {
    #[default]
    Text,
    Esc,
    /// Inside `ESC [`, with the parameter bytes so far.
    Csi,
    Paste,
}

#[derive(Debug, Default)]
pub struct LineBuffer {
    line: String,
    /// A UTF-8 character split across two reads.
    partial: Vec<u8>,
    mode: Mode,
    csi: Vec<u8>,
    /// How much of `PASTE_END` the paste has matched so far.
    paste_end: usize,
}

impl LineBuffer {
    /// Feeds one read of keys; returns the lines submitted with Enter in it.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut done = Vec::new();
        for &b in bytes {
            match self.mode {
                Mode::Text => self.text(b, &mut done),
                Mode::Esc => self.esc(b),
                Mode::Csi => self.csi(b),
                Mode::Paste => self.paste(b),
            }
        }
        done
    }

    fn text(&mut self, b: u8, done: &mut Vec<String>) {
        match b {
            0x1b => self.mode = Mode::Esc,
            b'\r' | b'\n' => {
                let line = std::mem::take(&mut self.line);
                self.partial.clear();
                // Without text it may still send something: an older prompt picked with an arrow.
                done.push(line.trim().to_owned());
            }
            0x7f | 0x08 => {
                self.partial.clear();
                self.line.pop();
            }
            0x03 | 0x15 => self.line.clear(),
            0x17 => {
                let kept = self.line.trim_end().len();
                self.line.truncate(kept);
                let start = self.line.rfind(char::is_whitespace).map_or(0, |i| i + 1);
                self.line.truncate(start);
            }
            b'\t' => self.push_char(' '),
            0..0x20 => {}
            _ => self.push_byte(b),
        }
    }

    fn esc(&mut self, b: u8) {
        self.mode = Mode::Text;
        match b {
            b'[' => {
                self.csi.clear();
                self.mode = Mode::Csi;
            }
            // Alt/Shift-Enter: a newline inside the message, not a submit.
            b'\r' | b'\n' => self.push_char('\n'),
            _ => {}
        }
    }

    fn csi(&mut self, b: u8) {
        if (0x40..=0x7e).contains(&b) {
            self.mode = if b == b'~' && self.csi == b"200" {
                self.paste_end = 0;
                Mode::Paste
            } else {
                Mode::Text
            };
        } else {
            self.csi.push(b);
        }
    }

    fn paste(&mut self, b: u8) {
        if PASTE_END.get(self.paste_end) == Some(&b) {
            self.paste_end += 1;
            if self.paste_end == PASTE_END.len() {
                self.mode = Mode::Text;
            }
            return;
        }
        // A partial match of the end marker was pasted text after all.
        let held: Vec<u8> = PASTE_END.iter().take(self.paste_end).copied().collect();
        self.paste_end = 0;
        for h in held {
            self.paste_byte(h);
        }
        if b == PASTE_END[0] {
            self.paste_end = 1;
        } else {
            self.paste_byte(b);
        }
    }

    fn paste_byte(&mut self, b: u8) {
        match b {
            b'\r' | b'\n' => self.push_char('\n'),
            b'\t' => self.push_char(' '),
            0..0x20 => {}
            _ => self.push_byte(b),
        }
    }

    fn push_byte(&mut self, b: u8) {
        self.partial.push(b);
        match std::str::from_utf8(&self.partial) {
            Ok(s) => {
                let s = s.to_owned();
                self.partial.clear();
                s.chars().for_each(|c| self.push_char(c));
            }
            // Wait for the rest of a character; give up on bytes that never form one.
            Err(e) if e.error_len().is_none() && self.partial.len() < 4 => {}
            Err(_) => self.partial.clear(),
        }
    }

    fn push_char(&mut self, c: char) {
        if self.line.chars().count() < MAX_CHARS {
            self.line.push(c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LineBuffer;

    fn lines(chunks: &[&[u8]]) -> Vec<String> {
        let mut b = LineBuffer::default();
        chunks.iter().flat_map(|c| b.feed(c)).collect()
    }

    #[test]
    fn plain_typing_with_backspace_and_enter() {
        assert_eq!(lines(&[b"helo", b"\x7flo", b" there\r"]), ["hello there"]);
    }

    #[test]
    fn chinese_split_across_reads() {
        let s = "补充：只要一个示例".as_bytes();
        let (a, b) = s.split_at(4);
        assert_eq!(lines(&[a, b, b"\r"]), ["补充：只要一个示例"]);
    }

    #[test]
    fn arrows_and_focus_reports_are_not_text() {
        assert_eq!(lines(&[b"ab\x1b[D\x1b[Ic\x1b[O\r"]), ["abc"]);
    }

    #[test]
    fn bracketed_paste_keeps_its_newlines_and_enter_inside_it_does_not_submit() {
        assert_eq!(
            lines(&[b"note: \x1b[200~line one\rline two\x1b[201~", b"\r"]),
            ["note: line one\nline two"]
        );
    }

    #[test]
    fn alt_enter_is_a_newline_and_ctrl_u_clears() {
        assert_eq!(lines(&[b"junk\x15first\x1b\rsecond\r"]), ["first\nsecond"]);
    }

    #[test]
    fn ctrl_w_drops_the_last_word_and_an_enter_alone_is_an_empty_line() {
        assert_eq!(
            lines(&[b"\r  \rkeep this wrong\x17word\r"]),
            ["", "", "keep this word"]
        );
    }
}
