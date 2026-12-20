//! Mouse reports for programs that asked for them (Claude Code's full-screen UI scrolls with the
//! wheel this way), and what the wheel does when they did not.

use alacritty_terminal::term::TermMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

/// Whether the program wants mouse reports at all.
#[must_use]
pub fn reporting(mode: TermMode) -> bool {
    mode.intersects(TermMode::MOUSE_MODE)
}

/// One report at cell `col`,`row` (0-based). `motion` marks a drag. SGR (1006) when the program
/// asked for it, else the X10 form, which cannot address past column/row 222.
#[must_use]
pub fn report(
    mode: TermMode,
    button: Button,
    col: u16,
    row: u16,
    press: bool,
    motion: bool,
) -> Option<Vec<u8>> {
    let mut code: u16 = match button {
        Button::Left => 0,
        Button::Middle => 1,
        Button::Right => 2,
        Button::WheelUp => 64,
        Button::WheelDown => 65,
    };
    if motion {
        code += 32;
    }
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if press { 'M' } else { 'm' };
        return Some(format!("\x1b[<{code};{};{}{end}", col + 1, row + 1).into_bytes());
    }
    if !press {
        code = 3;
    }
    let enc = |v: u16| u8::try_from(v + 33).ok().filter(|b| *b < 255);
    Some(vec![
        0x1b,
        b'[',
        b'M',
        u8::try_from(code + 32).ok()?,
        enc(col)?,
        enc(row)?,
    ])
}

/// The wheel without mouse reporting: on the alternate screen (pagers, full-screen programs) it
/// becomes arrow keys, as in other terminals; on the main screen it scrolls our own history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wheel {
    Send(Vec<u8>),
    Scroll(i32),
}

#[must_use]
pub fn wheel(mode: TermMode, lines: i32, col: u16, row: u16) -> Wheel {
    if lines == 0 {
        return Wheel::Scroll(0);
    }
    let up = lines > 0;
    let n = lines.unsigned_abs() as usize;
    if reporting(mode) {
        let b = if up {
            Button::WheelUp
        } else {
            Button::WheelDown
        };
        let one = report(mode, b, col, row, true, false).unwrap_or_default();
        return Wheel::Send(one.repeat(n));
    }
    if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
        let key: &[u8] = match (up, mode.contains(TermMode::APP_CURSOR)) {
            (true, true) => b"\x1bOA",
            (true, false) => b"\x1b[A",
            (false, true) => b"\x1bOB",
            (false, false) => b"\x1b[B",
        };
        return Wheel::Send(key.repeat(n));
    }
    Wheel::Scroll(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sgr_reports() {
        let m = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        assert_eq!(
            report(m, Button::Left, 0, 4, true, false),
            Some(b"\x1b[<0;1;5M".to_vec())
        );
        assert_eq!(
            report(m, Button::Left, 2, 4, false, false),
            Some(b"\x1b[<0;3;5m".to_vec())
        );
        assert_eq!(
            wheel(m, -2, 9, 0),
            Wheel::Send(b"\x1b[<65;10;1M\x1b[<65;10;1M".to_vec())
        );
    }

    #[test]
    fn x10_reports_and_its_limit() {
        let m = TermMode::MOUSE_REPORT_CLICK;
        assert_eq!(
            report(m, Button::Left, 0, 0, true, false),
            Some(vec![0x1b, b'[', b'M', 32, 33, 33])
        );
        assert_eq!(report(m, Button::Left, 300, 0, true, false), None);
    }

    #[test]
    fn wheel_without_reporting() {
        let alt = TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL;
        assert_eq!(wheel(alt, 1, 0, 0), Wheel::Send(b"\x1b[A".to_vec()));
        assert_eq!(wheel(TermMode::empty(), 3, 0, 0), Wheel::Scroll(3));
    }
}
