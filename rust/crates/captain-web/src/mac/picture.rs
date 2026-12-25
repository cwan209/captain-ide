//! A page as a small picture, without a window. A page that draws itself with an animation shows as
//! it is before that: `WebKit` runs none for a page nobody sees.

use std::path::Path;

use block2::RcBlock;
use objc2::runtime::AnyObject;
use objc2::{AnyThread as _, MainThreadMarker};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage, NSScreen};
use objc2_foundation::{NSDictionary, NSError, NSNumber, NSSize};
use objc2_web_kit::WKSnapshotConfiguration;

use super::Sheet;
use crate::Event;

/// The first screen of `file` at `place` (`#home`), as a PNG. It is laid out `size` points wide and
/// high, and the picture is made for `shown` points of width. Waits for as long as the page loads: the
/// caller ends it by dropping the future. Call it on the main thread.
///
/// # Errors
///
/// Why there is no picture, in the system's words.
pub async fn picture(
    file: &Path,
    place: &str,
    size: (u32, u32),
    shown: u32,
) -> Result<Vec<u8>, String> {
    let (sheet, events) = {
        let mtm = MainThreadMarker::new().ok_or("not on the main thread")?;
        let (sheet, events) = Sheet::open(file, mtm)?;
        sheet
            .view
            .setFrameSize(NSSize::new(size.0.into(), size.1.into()));
        sheet.go(place);
        (sheet, events)
    };
    loop {
        match events.recv().await {
            Ok(Event::Loaded) => break,
            Ok(Event::Failed(why)) => return Err(why),
            Ok(_) => {}
            Err(_) => return Err("the page is gone".to_owned()),
        }
    }
    let taken = take(&sheet, shown)?;
    taken.recv().await.map_err(|_| "no answer".to_owned())?
}

type Taken = async_channel::Receiver<Result<Vec<u8>, String>>;

fn take(sheet: &Sheet, shown: u32) -> Result<Taken, String> {
    let mtm = MainThreadMarker::new().ok_or("not on the main thread")?;
    let (tell, taken) = async_channel::bounded(1);
    let done = RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
        // SAFETY: `WebKit` passes live objects or null, on the main thread.
        let (image, error) = unsafe { (image.as_ref(), error.as_ref()) };
        let answer = image.and_then(png).ok_or_else(|| {
            error.map_or_else(
                || "no picture".to_owned(),
                |e| e.localizedDescription().to_string(),
            )
        });
        // Nobody listens any more once the future is dropped.
        let _ = tell.try_send(answer);
    });
    // Without a window the page does not know how fine the screen is.
    let fine = NSScreen::mainScreen(mtm).map_or(1., |s| s.backingScaleFactor());
    // SAFETY: see the module's comment in `mac`.
    unsafe {
        let config = WKSnapshotConfiguration::new(mtm);
        config.setSnapshotWidth(Some(&NSNumber::new_f64(f64::from(shown) * fine)));
        sheet
            .view
            .takeSnapshotWithConfiguration_completionHandler(Some(&config), &done);
    }
    Ok(taken)
}

fn png(image: &NSImage) -> Option<Vec<u8>> {
    let data = image.TIFFRepresentation()?;
    let pixels = NSBitmapImageRep::initWithData(NSBitmapImageRep::alloc(), &data)?;
    let none = NSDictionary::<_, AnyObject>::new();
    // SAFETY: no properties, so none of a wrong type.
    let png =
        unsafe { pixels.representationUsingType_properties(NSBitmapImageFileType::PNG, &none) }?;
    Some(png.to_vec())
}
