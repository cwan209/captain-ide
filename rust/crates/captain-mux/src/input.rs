//! Splits the raw bytes a client's terminal sends into keys the mux handles itself
//! (prefix, mouse, paste markers) and bytes that go straight to the focused program.

#[derive(Debug, PartialEq, Eq, Clone)]
pub enum Token {
    /// Bytes for the focused pane, unchanged.
    Raw(Vec<u8>),
    /// Ctrl+B, legacy (0x02) or kitty-encoded (`CSI 98;5u`).
    Prefix,
    /// SGR mouse report: button code, 0-based column/row, press (`M`) or release (`m`).
    Mouse {
        button: u16,
        x: u16,
        y: u16,
        press: bool,
    },
    PasteStart,
    PasteEnd,
    /// Reply to the colour queries the client sends at attach (OSC 10/11).
    Osc(Vec<u8>),
    /// Alt+H as the terminal sent it: `ESC h` (Option as Meta), kitty `CSI 104;3u`, or `˙`, what
    /// a Mac types for Option+H when Option is not Meta (iTerm2's and Terminal's default).
    Home(Vec<u8>),
}

const DOT_ABOVE: [u8; 2] = [0xcb, 0x99];

#[derive(Default, Debug)]
pub struct Tokenizer {
    pending: Vec<u8>,
}

enum Seq {
    /// A complete escape sequence of this many bytes.
    Complete(usize),
    /// The buffer ends inside a sequence.
    Incomplete,
}

fn csi_len(b: &[u8]) -> Seq {
    // b[0] = ESC, b[1] = '['
    for (i, &c) in b.iter().enumerate().skip(2) {
        if (0x40..=0x7e).contains(&c) {
            return Seq::Complete(i + 1);
        }
        if !(0x20..=0x3f).contains(&c) {
            // Not a CSI after all; treat ESC [ as two plain bytes.
            return Seq::Complete(2);
        }
    }
    Seq::Incomplete
}

fn osc_len(b: &[u8]) -> Seq {
    // Ends with BEL or ESC \
    let mut i = 2;
    while i < b.len() {
        if b[i] == 0x07 {
            return Seq::Complete(i + 1);
        }
        if b[i] == 0x1b {
            if i + 1 >= b.len() {
                return Seq::Incomplete;
            }
            if b[i + 1] == b'\\' {
                return Seq::Complete(i + 2);
            }
        }
        i += 1;
    }
    Seq::Incomplete
}

fn parse_sgr_mouse(seq: &[u8]) -> Option<Token> {
    // ESC [ < b ; x ; y (M|m)
    let body = seq.get(3..seq.len() - 1)?;
    let last = *seq.last()?;
    let s = std::str::from_utf8(body).ok()?;
    let mut it = s.split(';').map(|p| p.parse::<u16>().ok());
    let button = it.next()??;
    let x = it.next()??;
    let y = it.next()??;
    Some(Token::Mouse {
        button,
        x: x.saturating_sub(1),
        y: y.saturating_sub(1),
        press: last == b'M',
    })
}

impl Tokenizer {
    pub fn feed(&mut self, data: &[u8]) -> Vec<Token> {
        self.pending.extend_from_slice(data);
        let buf = std::mem::take(&mut self.pending);
        let mut out: Vec<Token> = Vec::new();
        let mut raw: Vec<u8> = Vec::new();
        let flush = |raw: &mut Vec<u8>, out: &mut Vec<Token>| {
            if !raw.is_empty() {
                out.push(Token::Raw(std::mem::take(raw)));
            }
        };
        let mut i = 0;
        while i < buf.len() {
            let b = buf[i];
            if b == 0x02 {
                flush(&mut raw, &mut out);
                out.push(Token::Prefix);
                i += 1;
                continue;
            }
            if buf[i..].starts_with(&DOT_ABOVE) {
                flush(&mut raw, &mut out);
                out.push(Token::Home(DOT_ABOVE.to_vec()));
                i += 2;
                continue;
            }
            if b != 0x1b {
                raw.push(b);
                i += 1;
                continue;
            }
            let rest = &buf[i..];
            if rest.len() == 1 {
                // A lone ESC at the end of a read is the Escape key: terminals send a whole
                // sequence in one write, so waiting would only add latency to Esc.
                raw.push(b);
                i += 1;
                continue;
            }
            let len = match rest[1] {
                b'[' => csi_len(rest),
                b']' => osc_len(rest),
                _ => Seq::Complete(2),
            };
            let n = match len {
                Seq::Complete(n) => n,
                Seq::Incomplete => {
                    self.pending = rest.to_vec();
                    break;
                }
            };
            let seq = &rest[..n];
            if rest[1] == b']' {
                flush(&mut raw, &mut out);
                out.push(Token::Osc(seq.to_vec()));
            } else if seq.starts_with(b"\x1b[<") && matches!(seq.last(), Some(b'M' | b'm')) {
                match parse_sgr_mouse(seq) {
                    Some(t) => {
                        flush(&mut raw, &mut out);
                        out.push(t);
                    }
                    None => raw.extend_from_slice(seq),
                }
            } else if seq == b"\x1b[200~" {
                flush(&mut raw, &mut out);
                out.push(Token::PasteStart);
            } else if seq == b"\x1b[201~" {
                flush(&mut raw, &mut out);
                out.push(Token::PasteEnd);
            } else if seq == b"\x1b[98;5u" {
                flush(&mut raw, &mut out);
                out.push(Token::Prefix);
            } else if seq == b"\x1bh" || seq == b"\x1b[104;3u" {
                flush(&mut raw, &mut out);
                out.push(Token::Home(seq.to_vec()));
            } else {
                raw.extend_from_slice(seq);
            }
            i += n;
        }
        flush(&mut raw, &mut out);
        out
    }
}

/// What a key after the prefix means. Arrow keys come as CSI or SS3 depending on cursor-key mode,
/// and with a kitty-protocol outer terminal letters may arrive as `CSI <code> u`.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum PrefixKey {
    Char(char),
    Arrow(crate::layout::Direction, bool),
    Other,
}

pub fn prefix_key(raw: &[u8]) -> PrefixKey {
    use crate::layout::Direction::{Down, Left, Right, Up};
    let arrow = |c: u8| match c {
        b'A' => Some(Up),
        b'B' => Some(Down),
        b'C' => Some(Right),
        b'D' => Some(Left),
        _ => None,
    };
    match raw {
        [b'\x1b', b'[' | b'O', c] => {
            arrow(*c).map_or(PrefixKey::Other, |d| PrefixKey::Arrow(d, false))
        }
        [b'\x1b', b'[', b'1', b';', m, c] => match arrow(*c) {
            // Modifier 5 = Ctrl, 3 = Alt; both resize, like tmux's C-arrow and M-arrow.
            Some(d) => PrefixKey::Arrow(d, matches!(m, b'5' | b'3')),
            None => PrefixKey::Other,
        },
        [c] if c.is_ascii() => PrefixKey::Char(char::from(*c)),
        _ => {
            if raw.starts_with(b"\x1b[") && raw.ends_with(b"u") {
                let body = &raw[2..raw.len() - 1];
                let code = std::str::from_utf8(body)
                    .ok()
                    .and_then(|s| s.split(';').next())
                    .and_then(|s| s.split(':').next())
                    .and_then(|s| s.parse::<u32>().ok())
                    .and_then(char::from_u32);
                if let Some(c) = code {
                    return PrefixKey::Char(c);
                }
            }
            PrefixKey::Other
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_prefix_mouse_and_text() {
        let mut t = Tokenizer::default();
        let toks = t.feed(b"ab\x02%\x1b[<0;10;5Mz");
        assert_eq!(
            toks,
            vec![
                Token::Raw(b"ab".to_vec()),
                Token::Prefix,
                Token::Raw(b"%".to_vec()),
                Token::Mouse {
                    button: 0,
                    x: 9,
                    y: 4,
                    press: true
                },
                Token::Raw(b"z".to_vec()),
            ]
        );
    }

    #[test]
    fn keeps_split_sequence_until_complete() {
        let mut t = Tokenizer::default();
        assert_eq!(t.feed(b"\x1b[<0;1"), vec![]);
        assert_eq!(
            t.feed(b";1m"),
            vec![Token::Mouse {
                button: 0,
                x: 0,
                y: 0,
                press: false
            }]
        );
    }

    #[test]
    fn alt_h_is_home_in_each_spelling_and_other_text_is_not() {
        let mut t = Tokenizer::default();
        assert_eq!(
            t.feed("a\x1bh˙\x1b[104;3u中".as_bytes()),
            vec![
                Token::Raw(b"a".to_vec()),
                Token::Home(b"\x1bh".to_vec()),
                Token::Home("˙".as_bytes().to_vec()),
                Token::Home(b"\x1b[104;3u".to_vec()),
                Token::Raw("中".as_bytes().to_vec()),
            ]
        );
        assert_eq!(t.feed(b"\x1bj"), vec![Token::Raw(b"\x1bj".to_vec())]);
    }

    #[test]
    fn lone_escape_is_passed_through() {
        let mut t = Tokenizer::default();
        assert_eq!(t.feed(b"\x1b"), vec![Token::Raw(b"\x1b".to_vec())]);
    }

    #[test]
    fn kitty_ctrl_b_is_prefix_and_shift_enter_passes() {
        let mut t = Tokenizer::default();
        assert_eq!(
            t.feed(b"\x1b[98;5u\x1b[13;2u"),
            vec![Token::Prefix, Token::Raw(b"\x1b[13;2u".to_vec())]
        );
    }

    #[test]
    fn utf8_text_is_raw() {
        let mut t = Tokenizer::default();
        let s = "中文🙂".as_bytes();
        assert_eq!(t.feed(s), vec![Token::Raw(s.to_vec())]);
    }

    #[test]
    fn prefix_keys() {
        use crate::layout::Direction;
        assert_eq!(prefix_key(b"%"), PrefixKey::Char('%'));
        assert_eq!(
            prefix_key(b"\x1b[C"),
            PrefixKey::Arrow(Direction::Right, false)
        );
        assert_eq!(
            prefix_key(b"\x1b[1;5D"),
            PrefixKey::Arrow(Direction::Left, true)
        );
        assert_eq!(prefix_key(b"\x1b[37;2u"), PrefixKey::Char('%'));
    }
}
