//! The OS accent color as `0xRRGGBB`, for the text selection.

#[cfg(target_os = "macos")]
pub fn system() -> Option<u32> {
    use objc2_app_kit::{NSColor, NSColorSpace};
    let color = NSColor::controlAccentColor().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
    let channel = |value: f64| (value.clamp(0., 1.) * 255.).round() as u32;
    Some((channel(color.redComponent()) << 16) | (channel(color.greenComponent()) << 8) | channel(color.blueComponent()))
}

#[cfg(not(target_os = "macos"))]
pub fn system() -> Option<u32> {
    None
}
