//! Text from the system's input methods: composed characters, dictation, the emoji panel.

use super::*;

impl EntityInputHandler for TermPane {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let marked = self.shared.borrow().marked.clone().unwrap_or_default();
        let units: Vec<u16> = marked.encode_utf16().collect();
        let range = range.start.min(units.len())..range.end.min(units.len());
        *adjusted = Some(range.clone());
        Some(String::from_utf16_lossy(&units[range]))
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled: bool,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let len = self
            .shared
            .borrow()
            .marked
            .as_ref()
            .map_or(0, |m| m.encode_utf16().count());
        Some(UTF16Selection {
            range: len..len,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _w: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.shared
            .borrow()
            .marked
            .as_ref()
            .filter(|m| !m.is_empty())
            .map(|m| 0..m.encode_utf16().count())
    }

    fn unmark_text(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        self.shared.borrow_mut().marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut sh = self.shared.borrow_mut();
        sh.marked = None;
        // A lone control character is the echo of a key `key_down` already sent and showed the
        // input method (`shows_ime_the_key`); sending it again would press Enter twice.
        if !text.is_empty() && !text.chars().all(char::is_control) {
            // Committed input-method text (pinyin → 中文) and plain typing that went through the
            // input method: the program sees it as typed characters.
            sh.send_typed(&keys::paste(text, false));
        }
        drop(sh);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _selected: Option<Range<usize>>,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.shared.borrow_mut().marked = (!text.is_empty()).then(|| text.to_owned());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _element: Bounds<Pixels>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let sh = self.shared.borrow();
        let (col, row) = sh
            .screen
            .term()
            .grid()
            .cursor
            .point
            .column
            .0
            .try_into()
            .ok()
            .zip(u16::try_from(sh.screen.term().grid().cursor.point.line.0.max(0)).ok())?;
        let col: u16 = col;
        let before = sh.marked.as_deref().map_or(0, |m| {
            let units: Vec<u16> = m.encode_utf16().collect();
            let head = String::from_utf16_lossy(&units[..range.start.min(units.len())]);
            unicode_width::UnicodeWidthStr::width(head.as_str())
        });
        let before = u16::try_from(before).unwrap_or(u16::MAX);
        let x = sh.origin.x + sh.cell.width * (f32::from(col) + f32::from(before));
        let y = sh.origin.y + sh.cell.height * f32::from(row);
        Some(Bounds::new(point(x, y), sh.cell))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
