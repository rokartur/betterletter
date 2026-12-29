//! The OS accent color as `0xRRGGBB`, for the text selection.

#[cfg(target_os = "macos")]
pub fn system() -> Option<u32> {
    use objc2_app_kit::{NSColor, NSColorSpace};
    let color = NSColor::controlAccentColor().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
    let channel = |value: f64| (value.clamp(0., 1.) * 255.).round() as u32;
    Some((channel(color.redComponent()) << 16) | (channel(color.greenComponent()) << 8) | channel(color.blueComponent()))
}

/// What the desktop said last; no color is this large.
#[cfg(target_os = "linux")]
static KNOWN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);

#[cfg(target_os = "linux")]
pub fn system() -> Option<u32> {
    Some(KNOWN.load(std::sync::atomic::Ordering::Relaxed)).filter(|color| *color != u32::MAX)
}

/// Asks the desktop for the color, and takes each new one into use.
#[cfg(all(target_os = "linux", not(test)))]
pub fn follow(cx: &mut gpui_kit::App) {
    use ashpd::desktop::{Color, settings::Settings};
    use futures_lite::StreamExt as _;
    fn take(color: Color, cx: &mut gpui_kit::AsyncApp) {
        let parts = [color.red(), color.green(), color.blue()];
        // A desktop without an accent of its own names one that cannot be.
        let known = if parts.iter().all(|part| (0. ..=1.).contains(part)) { parts.iter().fold(0, |sum, part| (sum << 8) | (part * 255.).round() as u32) } else { u32::MAX };
        if KNOWN.swap(known, std::sync::atomic::Ordering::Relaxed) != known {
            cx.update(crate::ui::theme::renew_everywhere);
        }
    }
    cx.spawn(async move |cx| {
        let Ok(settings) = Settings::new().await else { return };
        let changes = settings.receive_accent_color_changed().await;
        if let Ok(color) = settings.accent_color().await {
            take(color, cx);
        }
        let Ok(changes) = changes else { return };
        let mut changes = std::pin::pin!(changes);
        while let Some(color) = changes.next().await {
            take(color, cx);
        }
    })
    .detach();
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn system() -> Option<u32> {
    None
}
