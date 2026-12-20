//! The Dock icon's badge: how many things wait on the person. macOS only; elsewhere a no-op.

/// Sets the badge (`None` clears it). Must run on the main thread, where GPUI runs app code.
#[cfg(target_os = "macos")]
pub fn set_badge(label: Option<&str>) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::NSString;

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let tile = NSApplication::sharedApplication(mtm).dockTile();
    let text = label.map(NSString::from_str);
    tile.setBadgeLabel(text.as_deref());
}

#[cfg(not(target_os = "macos"))]
pub fn set_badge(_label: Option<&str>) {}
