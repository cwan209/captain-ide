use super::*;

#[test]
fn answers_device_attributes_and_colour_queries() {
    let mut s = Screen::new(80, 24, 100);
    let out = s.write(b"\x1b[c\x1b]11;?\x07");
    let reply = String::from_utf8_lossy(&out.reply);
    assert!(reply.starts_with("\x1b[?"), "{reply:?}");
    assert!(reply.contains("]11;rgb:0000/0000/0000"), "{reply:?}");
}

#[test]
fn sizes_from_clients_are_bounded() {
    let mut s = Screen::new(u16::MAX, u16::MAX, 0);
    assert_eq!(s.size(), (1000, 1000));
    s.resize(80, 24);
    s.resize(u16::MAX, u16::MAX);
    assert_eq!(s.size(), (1000, 1000));
}

#[test]
fn probe_and_text() {
    let mut s = Screen::new(10, 3, 100);
    s.write(b"one\r\ntwo\r\nthree\r\nfour 1234567890");
    let p = s.probe();
    assert_eq!(p.lines, vec!["three", "four 12345", "67890"]);
    assert_eq!(p.cursor, Cursor { row: 2, col: 5 });
    assert_eq!(s.text(2), "three\nfour 1234567890");
    assert_eq!(s.text(10), "one\ntwo\nthree\nfour 1234567890");
}

#[test]
fn ground_tracks_split_sequences() {
    let mut s = Screen::new(10, 3, 0);
    s.write(b"\x1b[3");
    assert!(!s.at_ground());
    s.write(b"1m\x1b]0;ti");
    assert!(!s.at_ground());
    s.write(b"tle\x1b\\");
    assert!(s.at_ground());
    s.write(&"中".as_bytes()[..2]);
    assert!(!s.at_ground());
    s.write(&"中".as_bytes()[2..]);
    assert!(s.at_ground());
}

#[test]
fn mouse_selection_copies_text() {
    let mut s = Screen::new(20, 3, 10);
    s.write(b"hello world\r\nsecond line");
    s.select_start(6, 0, false);
    s.select_update(5, 1);
    assert_eq!(s.selection_text().as_deref(), Some("world\nsecond"));
    assert!(s.selection_range().is_some());
    assert!(s.clear_selection());
    assert_eq!(s.selection_text(), None);
    // From right to left: the same cells.
    s.select_start(5, 1, false);
    s.select_update(6, 0);
    assert_eq!(s.selection_text().as_deref(), Some("world\nsecond"));
    s.select_whole(8, 0, false);
    assert_eq!(s.selection_text().as_deref(), Some("world"));
}

#[test]
fn title_and_bell() {
    let mut s = Screen::new(10, 3, 0);
    let out = s.write(b"\x1b]2;hello\x07\x07");
    assert_eq!(out.title, Some(Title::Set("hello".into())));
    assert!(out.bell);
}

#[test]
fn notifications_are_kept_for_the_real_terminal() {
    let mut s = Screen::new(20, 3, 0);
    let out = s.write(b"a\x1b]9;Claude needs you\x07b\x1b]0;title\x07\x1b]777;notify;T;B\x1b\\");
    assert_eq!(
        out.notify,
        vec![
            b"\x1b]9;Claude needs you\x07".to_vec(),
            b"\x1b]777;notify;T;B\x07".to_vec()
        ]
    );
    // Split across writes, as pty reads split them.
    assert!(s.write(b"\x1b]99;i=1;he").notify.is_empty());
    assert_eq!(
        s.write(b"llo\x1b\\").notify,
        vec![b"\x1b]99;i=1;hello\x07".to_vec()]
    );
    assert_eq!(s.probe().lines[0], "ab");
}

#[test]
fn notifications_carry_only_printable_text() {
    let mut s = Screen::new(20, 3, 0);
    // An ESC that is not ST ends the OSC: the nested clipboard write must not reach the
    // real terminal inside the notification.
    assert!(
        s.write(b"\x1b]9;hi\x1b]52;c;ZWNobyBwd25lZAo=\x1b[2J\x07")
            .notify
            .is_empty()
    );
    assert!(s.write(b"\x1b]9;a\x1b7b\x07").notify.is_empty());
    assert!(s.write(b"\x1b]9;a\tb\x07").notify.is_empty());
    assert!(
        s.write("\x1b]9;a\u{9b}2Jb\x07".as_bytes())
            .notify
            .is_empty()
    );
    assert!(s.write(b"\x1b]9;a\x7fb\x07").notify.is_empty());
    assert!(s.write(b"\x1b]9;\xff\x07").notify.is_empty());
    assert_eq!(
        s.write(b"\x1b]9;msg\x07").notify,
        vec![b"\x1b]9;msg\x07".to_vec()]
    );
    assert_eq!(
        s.write(b"\x1b]9;msg\x1b\\").notify,
        vec![b"\x1b]9;msg\x07".to_vec()]
    );
    assert_eq!(
        s.write("\x1b]9;任务需要你\x07".as_bytes()).notify,
        vec!["\x1b]9;任务需要你\x07".as_bytes().to_vec()]
    );
    assert!(s.at_ground());
}

#[test]
fn snapshot_rebuilds_the_same_screen() {
    let mut a = Screen::new(12, 4, 100);
    a.write(
            "l1\r\nl2\r\n\x1b[1;31mred\x1b[0m 中文\r\nwrap-me-around-xx\r\n\x1b[?2004h\x1b[>1u\x1b[2;3H"
                .as_bytes(),
        );
    let snap = a.snapshot_ansi(true);
    let mut b = Screen::new(12, 4, 100);
    b.write(snap.as_bytes());
    assert_eq!(a.probe(), b.probe());
    assert_eq!(a.text(100), b.text(100));
    assert_eq!(a.mode(), b.mode());
    let cell = |s: &Screen| s.term().grid()[Line(0)][Column(0)].clone();
    assert_eq!(cell(&a).fg, cell(&b).fg);
    assert!(cell(&b).flags.contains(Flags::BOLD));
}

#[test]
fn a_frame_that_never_ends_still_shows() {
    let mut s = Screen::new(10, 3, 0);
    s.write(b"a\x1b[?2026h\r\nb");
    assert_eq!(s.probe().lines, vec!["a", "b", ""]);
    s.write(b"\r\nc\x1b[?2026l");
    assert_eq!(s.probe().lines, vec!["a", "b", "c"]);

    let mut s = Screen::new(10, 3, 0).holding_frames();
    s.write(b"a\x1b[?2026h\r\nb\x1b[6n");
    assert_eq!(s.probe().lines, vec!["a", "", ""]);
    assert!(s.held_until().is_some());
    assert_eq!(s.let_go().reply, b"\x1b[2;2R");
    assert_eq!(s.probe().lines, vec!["a", "b", ""]);
    assert!(s.held_until().is_none());
    s.write(b"\x1b[?2026h\r\nc\x1b[?2026l");
    assert_eq!(s.probe().lines, vec!["a", "b", "c"]);
}

#[test]
fn a_snapshot_in_a_frame_goes_on_where_it_was_taken() {
    let (half, rest) = (b"\x1b[?2026h\x1b[2J\x1b[Hone\r\n", b"two\x1b[?2026l");
    let mut a = Screen::new(10, 3, 0);
    a.write(half);
    let mut b = Screen::new(10, 3, 0).holding_frames();
    b.write(a.snapshot_ansi(true).as_bytes());
    a.write(rest);
    b.write(rest);
    assert_eq!(b.probe().lines, vec!["one", "two", ""]);
    assert_eq!(a.probe(), b.probe());
}

#[test]
fn a_snapshot_keeps_the_columns_after_a_tab() {
    let mut a = Screen::new(30, 3, 0);
    a.write(b"\tmodified:\ta.rs\r\nx\ty");
    let mut b = Screen::new(30, 3, 0);
    b.write(a.snapshot_ansi(true).as_bytes());
    assert_eq!(b.probe().lines[0], "        modified:       a.rs");
    assert_eq!(b.probe().lines[1], "x       y");
}

#[test]
fn a_sequence_given_up_ends() {
    let mut s = Screen::new(10, 3, 0);
    for given_up in [&b"\x1b[3\x18"[..], b"\x1b]0;t\x18", b"\x1bP1\x1a"] {
        s.write(given_up);
        assert!(s.at_ground());
    }
    assert!(s.write(b"\x1b]9;hi\x18").notify.is_empty());
    assert_eq!(s.write(b"\x1b]9;hi\x07").notify.len(), 1);
}

#[test]
fn a_snapshot_keeps_the_rows_below_an_emptied_one() {
    let mut a = Screen::new(10, 5, 100);
    a.write(b"abcdefghijkl\r\nbelow\x1b[2;1H\x1b[2K");
    assert_eq!(a.probe().lines, vec!["abcdefghij", "", "below", "", ""]);
    let mut b = Screen::new(10, 5, 100);
    b.write(a.snapshot_ansi(true).as_bytes());
    assert_eq!(a.probe(), b.probe());
}

#[test]
fn a_snapshot_goes_on_in_the_colours_it_was_taken_in() {
    let mut a = Screen::new(10, 4, 100);
    a.write(b"\x1b[?1007l\x1b[1;31;44mone\r\ntw");
    let mut b = Screen::new(10, 4, 100);
    b.write(a.snapshot_ansi(true).as_bytes());
    assert_eq!(a.mode(), b.mode());
    a.write(b"o\r\nx");
    b.write(b"o\r\nx");
    assert_eq!(a.snapshot_ansi(true), b.snapshot_ansi(true));
    assert_eq!(b.probe().lines, vec!["one", "two", "x", ""]);
    let cell = &b.term().grid()[Line(2)][Column(0)];
    assert_eq!(cell.c, 'x');
    assert!(cell.flags.contains(Flags::BOLD));
}

/// A long line with a background left a stripe behind its last row after a reconnect.
#[test]
fn a_snapshot_colours_no_more_of_a_wrapped_line_than_the_line_has() {
    let mut a = Screen::new(10, 3, 100);
    // The clear leaves four rows above, so the snapshot's line wraps on its last row and scrolls.
    a.write(b"1\r\n2\r\n3\r\n4\r\n5\x1b[2J\x1b[H\x1b[44mABCDEFGHIJKL\x1b[0m");
    let mut b = Screen::new(10, 3, 100);
    b.write(a.snapshot_ansi(true).as_bytes());
    let bg = |s: &Screen| -> Vec<_> {
        let grid = s.term().grid();
        (0..3)
            .flat_map(|y| (0..10).map(move |x| grid[Line(y)][Column(x)].bg))
            .collect()
    };
    assert_eq!(bg(&a), bg(&b));
    assert_eq!(a.text(100), b.text(100));
}
