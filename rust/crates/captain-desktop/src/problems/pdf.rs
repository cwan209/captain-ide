//! The bundle: one PDF, a page per report, with the sentence, where and when, and the picture. One
//! file moves off a machine in one go, and Preview shows exactly what is about to leave.

use std::path::{Path, PathBuf};

use krilla::color::rgb;
use krilla::geom::{Point, Size, Transform};
use krilla::image::Image;
use krilla::page::PageSettings;
use krilla::paint::Fill;
use krilla::text::{Font, TextDirection};
use krilla::{Data, Document};
use unicode_width::UnicodeWidthChar as _;

use super::store::{Problem, Problems, write_private};
use crate::{t, tf};

const WIDTH: f32 = 1280.;
const MARGIN: f32 = 40.;
const TITLE: f32 = 24.;
const SMALL: f32 = 14.;

/// Fonts with both Chinese and Latin letters, macOS's first; the last is for Linux test runs.
const FONTS: [&str; 5] = [
    "/System/Library/Fonts/Hiragino Sans GB.ttc",
    "/System/Library/Fonts/STHeiti Medium.ttc",
    "/System/Library/Fonts/STHeiti Light.ttc",
    "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
];

fn font() -> Option<Font> {
    FONTS
        .iter()
        .find_map(|p| Font::new(std::fs::read(p).ok()?.into(), 0))
}

/// Writes every report into one PDF beside them and returns its path. `day` names the file.
///
/// # Errors
/// What to tell the person. A page is never dropped in silence.
pub fn pack(all: &Problems, list: &[Problem], day: &str) -> Result<PathBuf, String> {
    let to = all.dir().join(tf!(
        "Captain问题报告-{}.pdf",
        "Captain-problems-{}.pdf",
        day
    ));
    let bytes = render(all, list)?;
    write_private(&to, &bytes).map_err(|e| failed(&e.to_string()))?;
    Ok(to)
}

fn failed(why: &str) -> String {
    tf!("没能打包：{}", "Could not make the PDF: {}", why)
}

fn render(all: &Problems, list: &[Problem]) -> Result<Vec<u8>, String> {
    let font = font().ok_or_else(|| {
        failed(t!(
            "这台电脑上找不到能用的字体",
            "no usable font on this computer"
        ))
    })?;
    let mut doc = Document::new();
    for (i, p) in list.iter().enumerate() {
        page(&mut doc, &font, i + 1, p, &all.picture(&p.id))
            .map_err(|e| failed(&tf!("第 {} 条：{}", "report {}: {}", i + 1, e)))?;
    }
    doc.finish().map_err(|e| failed(&format!("{e:?}")))
}

#[allow(clippy::cast_precision_loss)] // pixels of a window, lines of a sentence
fn page(doc: &mut Document, font: &Font, n: usize, p: &Problem, png: &Path) -> Result<(), String> {
    let bytes = std::fs::read(png).map_err(|e| e.to_string())?;
    let picture = Image::from_png(Data::from(bytes), true)?;
    let (pw, ph) = picture.size();
    let shown_w = WIDTH - 2. * MARGIN;
    let shown_h = shown_w * ph as f32 / pw.max(1) as f32;
    let title = wrap(&format!("{n}. {}", p.text), TITLE, shown_w);
    let about = wrap(
        // macOS's Chinese font has no "›" and would show an empty box.
        &format!("{} · {} · {}", p.page.replace('›', ">"), p.at, p.about),
        SMALL,
        shown_w,
    );
    let text_h = title.len() as f32 * TITLE * 1.4 + about.len() as f32 * SMALL * 1.5;
    // The page is as tall as its report: one picture never splits over two pages.
    let height = MARGIN + text_h + 12. + shown_h + MARGIN;
    let settings = PageSettings::from_wh(WIDTH, height).ok_or("page size")?;
    let mut page = doc.start_page_with(settings);
    let mut s = page.surface();
    let mut y = MARGIN;
    for (lines, size, step, grey) in [(&title, TITLE, 1.4, 17), (&about, SMALL, 1.5, 102)] {
        s.set_fill(Some(Fill {
            paint: rgb::Color::new(grey, grey, grey).into(),
            ..Fill::default()
        }));
        for line in lines {
            y += size * step;
            let at = Point::from_xy(MARGIN, y - size * 0.4);
            s.draw_text(at, font.clone(), size, line, false, TextDirection::Auto);
        }
    }
    s.push_transform(&Transform::from_translate(MARGIN, y + 12.));
    s.draw_image(
        picture,
        Size::from_wh(shown_w, shown_h).ok_or("picture size")?,
    );
    s.pop();
    s.finish();
    page.finish();
    Ok(())
}

/// Breaks text to a width, counting a Chinese character as one em and a Latin one as 0.6: a little
/// wide, so a line never runs off the page. Breaks at a space when the line has one near its end.
#[allow(clippy::cast_precision_loss)] // character widths are 0, 1 or 2
fn wrap(text: &str, size: f32, width: f32) -> Vec<String> {
    let wide = |c: char| match c.width() {
        Some(2) => size,
        Some(0) => 0.,
        _ => size * 0.6,
    };
    let mut out = Vec::new();
    for para in text.lines() {
        let (mut line, mut used) = (String::new(), 0.);
        for c in para.chars() {
            if used + wide(c) > width {
                let rest = match line.rfind(' ') {
                    Some(i) if i > line.len() * 2 / 3 => line.split_off(i + 1),
                    _ => String::new(),
                };
                out.push(std::mem::replace(&mut line, rest));
                used = line.chars().map(wide).sum();
            }
            line.push(c);
            used += wide(c);
        }
        out.push(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use image::{Rgba, RgbaImage};

    use super::*;

    #[test]
    fn long_text_wraps_within_the_page() {
        let lines = wrap(&"这个按钮点了没反应".repeat(20), TITLE, 1200.);
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|l| l.chars().count() <= 50), "{lines:?}");
        assert_eq!(wrap("a\nb", TITLE, 1200.), ["a", "b"]);
        let en = wrap(&"button does nothing ".repeat(10), TITLE, 1200.);
        assert!(en[0].ends_with(' '), "breaks between words: {en:?}");
    }

    #[test]
    fn every_report_gets_a_page() {
        let tmp = tempfile::tempdir().unwrap();
        let all = Problems::new(tmp.path());
        for (text, h) in [("字太小，看不清 the label", 820), ("第二条", 600)] {
            let p = Problem {
                text: text.into(),
                page: "主页".into(),
                at: "2026-12-22 09:41".into(),
                about: "Captain v0.3.2".into(),
                ..Problem::default()
            };
            let white = RgbaImage::from_pixel(1280, h, Rgba([240, 240, 240, 255]));
            all.add(p, white, &[]).unwrap();
        }
        let pdf = pack(&all, &all.list(), "2026-12-22").unwrap();
        let bytes = std::fs::read(&pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        if let Some(keep) = std::env::var_os("CAPTAIN_DESKTOP_PDF_OUT") {
            std::fs::copy(&pdf, keep).unwrap();
        }
        // The PDF sits beside the reports and is not one of them.
        assert_eq!(all.list().len(), 2);
        std::fs::write(all.picture(&all.list()[0].id), "no picture").unwrap();
        let said = pack(&all, &all.list(), "2026-12-22").unwrap_err();
        assert!(said.contains("第 1 条"), "{said}");
    }
}
