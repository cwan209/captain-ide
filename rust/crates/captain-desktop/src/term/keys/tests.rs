use super::*;

fn press(key: Key, mods: Mods, text: Option<&str>) -> KeyPress {
    KeyPress {
        key,
        mods,
        text: text.map(str::to_owned),
        repeat: false,
    }
}

const NONE: Mods = Mods {
    shift: false,
    alt: false,
    ctrl: false,
    cmd: false,
};
const SHIFT: Mods = Mods {
    shift: true,
    ..NONE
};
const CTRL: Mods = Mods { ctrl: true, ..NONE };
const ALT: Mods = Mods { alt: true, ..NONE };
const LEGACY: Modes = Modes {
    kitty: 0,
    app_cursor: false,
    line: true,
};
const DISAMBIGUATE: Modes = Modes {
    kitty: KITTY_DISAMBIGUATE,
    app_cursor: false,
    line: true,
};

fn enc(p: &KeyPress, m: Modes) -> String {
    String::from_utf8(encode(p, m).unwrap_or_default()).unwrap_or_default()
}

#[test]
fn shift_enter_is_its_own_key_under_kitty() {
    assert_eq!(
        enc(&press(Key::Enter, SHIFT, None), DISAMBIGUATE),
        "\x1b[13;2u"
    );
    assert_eq!(enc(&press(Key::Enter, NONE, None), DISAMBIGUATE), "\r");
}

#[test]
fn shift_enter_without_kitty_is_alt_enter() {
    assert_eq!(enc(&press(Key::Enter, SHIFT, None), LEGACY), "\x1b\r");
    assert_eq!(enc(&press(Key::Enter, NONE, None), LEGACY), "\r");
}

#[test]
fn disambiguate_keeps_text_as_text() {
    assert_eq!(
        enc(&press(Key::Char('a'), NONE, Some("a")), DISAMBIGUATE),
        "a"
    );
    assert_eq!(
        enc(&press(Key::Char('a'), SHIFT, Some("A")), DISAMBIGUATE),
        "A"
    );
    assert_eq!(enc(&press(Key::Space, NONE, Some(" ")), DISAMBIGUATE), " ");
    assert_eq!(
        enc(&press(Key::Escape, NONE, None), DISAMBIGUATE),
        "\x1b[27u"
    );
    assert_eq!(
        enc(&press(Key::Char('c'), CTRL, None), DISAMBIGUATE),
        "\x1b[99;5u"
    );
    assert_eq!(
        enc(&press(Key::Char('b'), ALT, None), DISAMBIGUATE),
        "\x1b[98;3u"
    );
    assert_eq!(
        enc(&press(Key::Backspace, NONE, None), DISAMBIGUATE),
        "\x7f"
    );
    assert_eq!(
        enc(&press(Key::Tab, SHIFT, None), DISAMBIGUATE),
        "\x1b[9;2u"
    );
}

#[test]
fn all_keys_as_escapes_with_text_and_alternates() {
    let all = Modes {
        kitty: KITTY_DISAMBIGUATE | KITTY_ALL_AS_ESCAPES,
        app_cursor: false,
        line: true,
    };
    assert_eq!(
        enc(&press(Key::Char('a'), NONE, Some("a")), all),
        "\x1b[97u"
    );
    assert_eq!(enc(&press(Key::Enter, NONE, None), all), "\x1b[13u");
    let full = Modes {
        kitty: 31,
        app_cursor: false,
        line: true,
    };
    assert_eq!(
        enc(&press(Key::Char('a'), SHIFT, Some("A")), full),
        "\x1b[97:65;2;65u"
    );
    let mut held = press(Key::Char('x'), NONE, Some("x"));
    held.repeat = true;
    assert_eq!(enc(&held, full), "\x1b[120;1:2;120u");
}

#[test]
fn cursor_keys_in_every_mode() {
    assert_eq!(enc(&press(Key::Up, NONE, None), LEGACY), "\x1b[A");
    let app = Modes {
        kitty: 0,
        app_cursor: true,
        line: true,
    };
    assert_eq!(enc(&press(Key::Up, NONE, None), app), "\x1bOA");
    assert_eq!(enc(&press(Key::Left, CTRL, None), LEGACY), "\x1b[1;5D");
    assert_eq!(enc(&press(Key::Up, SHIFT, None), DISAMBIGUATE), "\x1b[1;2A");
    assert_eq!(enc(&press(Key::F(1), NONE, None), LEGACY), "\x1bOP");
    assert_eq!(enc(&press(Key::F(5), NONE, None), LEGACY), "\x1b[15~");
    assert_eq!(enc(&press(Key::F(6), NONE, None), LEGACY), "\x1b[17~");
    assert_eq!(enc(&press(Key::F(10), NONE, None), LEGACY), "\x1b[21~");
    assert_eq!(enc(&press(Key::F(11), NONE, None), LEGACY), "\x1b[23~");
    assert_eq!(enc(&press(Key::F(12), SHIFT, None), LEGACY), "\x1b[24;2~");
    assert_eq!(enc(&press(Key::PageUp, NONE, None), LEGACY), "\x1b[5~");
    assert_eq!(enc(&press(Key::Delete, ALT, None), LEGACY), "\x1b[3;3~");
}

#[test]
fn legacy_control_and_alt() {
    assert_eq!(enc(&press(Key::Char('c'), CTRL, None), LEGACY), "\x03");
    assert_eq!(enc(&press(Key::Char('['), CTRL, None), LEGACY), "\x1b");
    assert_eq!(enc(&press(Key::Char('b'), ALT, Some("b")), LEGACY), "\x1bb");
    assert_eq!(enc(&press(Key::Tab, SHIFT, None), LEGACY), "\x1b[Z");
    assert_eq!(enc(&press(Key::Backspace, NONE, None), LEGACY), "\x7f");
    assert_eq!(enc(&press(Key::Char('ü'), NONE, Some("ü")), LEGACY), "ü");
}

#[test]
fn command_keys_stay_in_the_app() {
    let cmd = Mods { cmd: true, ..NONE };
    assert_eq!(encode(&press(Key::Char('v'), cmd, Some("v")), LEGACY), None);
    assert_eq!(
        encode(&press(Key::Char('v'), cmd, Some("v")), DISAMBIGUATE),
        None
    );
}

#[test]
fn option_arrows_go_by_word_in_a_shell() {
    assert_eq!(enc(&press(Key::Left, ALT, None), LEGACY), "\x1bb");
    assert_eq!(enc(&press(Key::Right, ALT, None), LEGACY), "\x1bf");
    assert_eq!(enc(&press(Key::Up, ALT, None), LEGACY), "\x1b[1;3A");
    // A program that asked for exact keys gets them.
    assert_eq!(enc(&press(Key::Left, ALT, None), DISAMBIGUATE), "\x1b[1;3D");
}

#[test]
fn command_arrows_and_backspace_edit_the_line_but_not_a_full_screen_program() {
    let cmd = Mods { cmd: true, ..NONE };
    let full = Modes {
        line: false,
        ..LEGACY
    };
    for (key, bytes) in [
        (Key::Left, "\x01"),
        (Key::Right, "\x05"),
        (Key::Backspace, "\x15"),
    ] {
        assert_eq!(enc(&press(key, cmd, None), LEGACY), bytes);
        assert_eq!(enc(&press(key, cmd, None), DISAMBIGUATE), bytes);
        assert_eq!(encode(&press(key, cmd, None), full), None);
        let shifted = Mods { shift: true, ..cmd };
        assert_eq!(encode(&press(key, shifted, None), LEGACY), None);
    }
}

#[test]
fn paste_is_bracketed_and_cannot_close_early() {
    assert_eq!(paste("a\nb", false), b"a\rb".to_vec());
    assert_eq!(paste("x\x1b[201~y", true), b"\x1b[200~xy\x1b[201~".to_vec());
}
