//! Default colours for programs that use the 16/256-colour palette. Dark, close to Terminal.app's
//! "Pro"-ish defaults; a theme setting comes with the G1 design tokens.

use alacritty_terminal::vte::ansi::Rgb;

#[derive(Debug, Clone)]
pub struct Palette {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    pub selection: Rgb,
    pub preedit_bg: Rgb,
    /// Search matches, and the one the person is on. Neutral tints: red and green are reserved
    /// for "needs you" and "success" (DESKTOP-PLAN §4).
    pub found: Rgb,
    pub found_current: Rgb,
    ansi: [Rgb; 16],
}

const fn rgb(v: u32) -> Rgb {
    Rgb {
        r: ((v >> 16) & 0xff) as u8,
        g: ((v >> 8) & 0xff) as u8,
        b: (v & 0xff) as u8,
    }
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            foreground: rgb(0x00e5_e5e5),
            background: rgb(0x001c_1c1e),
            cursor: rgb(0x00d0_d0d0),
            selection: rgb(0x0044_4a58),
            preedit_bg: rgb(0x0033_3a48),
            found: rgb(0x0040_4f6e),
            found_current: rgb(0x0063_7fb8),
            ansi: [
                rgb(0x0000_0000),
                rgb(0x00d7_5f5f),
                rgb(0x0087_af5f),
                rgb(0x00d7_af5f),
                rgb(0x005f_87d7),
                rgb(0x00af_87d7),
                rgb(0x005f_afaf),
                rgb(0x00c6_c6c6),
                rgb(0x0076_7676),
                rgb(0x00ff_8787),
                rgb(0x00af_d787),
                rgb(0x00ff_d787),
                rgb(0x0087_afff),
                rgb(0x00d7_afff),
                rgb(0x0087_d7d7),
                rgb(0x00ff_ffff),
            ],
        }
    }
}

impl Palette {
    /// Colour `i` of the xterm 256-colour table (16 base, 6×6×6 cube, 24 greys).
    #[must_use]
    pub fn indexed(&self, i: usize) -> Rgb {
        match i {
            0..=15 => self.ansi[i],
            16..=231 => {
                let n = i - 16;
                let level = |v: usize| -> u8 {
                    if v == 0 {
                        0
                    } else {
                        u8::try_from(55 + v * 40).unwrap_or(u8::MAX)
                    }
                };
                Rgb {
                    r: level(n / 36),
                    g: level((n / 6) % 6),
                    b: level(n % 6),
                }
            }
            232..=255 => {
                let v = u8::try_from(8 + (i - 232) * 10).unwrap_or(u8::MAX);
                Rgb { r: v, g: v, b: v }
            }
            _ => self.foreground,
        }
    }
}
