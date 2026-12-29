use std::borrow::Cow;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::input::CursorBlink;
use gpui_kit::component::{Theme, ThemeMode, ThemeSet};
use gpui_kit::{App, Window};

use crate::accent;
use crate::settings::{Appearance, Settings};

/// libadwaita's default blue, for a Linux desktop whose portal reports no accent.
const FALLBACK_ACCENT: u32 = 0x3584e4;

/// The families `assets/theme.json` names and `ui::DISPLAY_FONT`, each OFL with its license beside it: Inter 4.1 and Geist 1.10
/// at @rokartur/ui's two weights, JetBrains Mono 2.304.
const FONTS: [&[u8]; 5] = [
    include_bytes!("../../assets/fonts/inter/Inter-Regular.ttf"),
    include_bytes!("../../assets/fonts/inter/Inter-Medium.ttf"),
    include_bytes!("../../assets/fonts/geist/Geist-Regular.ttf"),
    include_bytes!("../../assets/fonts/geist/Geist-Medium.ttf"),
    include_bytes!("../../assets/fonts/jetbrains-mono/JetBrainsMono-Regular.ttf"),
];

/// Loads the @rokartur/ui fonts; once, before the first window.
pub fn load_fonts(cx: &mut App) {
    cx.text_system().add_fonts(FONTS.map(Cow::Borrowed).to_vec()).expect("the bundled fonts load");
}

/// Installs the @rokartur/ui palette (`assets/theme.json`, its `styles.css` tokens in sRGB) with the system accent as
/// the text selection color; the system's appearance applies unless the settings pick one.
pub fn install(window: &mut Window, cx: &mut App) {
    renew(cx);
    // A caret that blinks forever redraws the composer twice a second, which alone breaks the idle CPU budget.
    Theme::update(cx, |theme| theme.cursor_blink = CursorBlink::blinking(Duration::from_millis(500)).with_idle_timeout(Duration::from_secs(10)));
    #[cfg(feature = "driver")]
    slow_down(cx);
    apply_mode(window, cx);
    // macOS resolves its accent per appearance, so it is read again on each switch.
    window
        .observe_window_appearance(|window, cx| {
            renew(cx);
            apply_mode(window, cx);
        })
        .detach();
}

/// Everything that moves takes `BETTERLETTER_SLOW` times as long, for pictures of what is on its way.
#[cfg(feature = "driver")]
fn slow_down(cx: &mut App) {
    // Pictures of a window have nothing of what hangs out of it.
    if std::env::var_os("BETTERLETTER_INSIDE").is_some() {
        gpui_kit::base::set_popups_beyond_window(false, cx);
    }
    let Some(times) = std::env::var("BETTERLETTER_SLOW").ok().and_then(|times| times.parse::<u32>().ok()) else { return };
    let usual = gpui_kit::component::MotionTokens::default();
    Theme::update(cx, |theme| {
        theme.motion.duration_fast = usual.duration_fast * times;
        theme.motion.duration_normal = usual.duration_normal * times;
        theme.motion.duration_slow = usual.duration_slow * times;
    });
}

/// The palette with the accent and the font of now; `apply_mode` then takes it into use.
pub fn renew(cx: &mut App) {
    let fixed = cx.global::<Settings>().fixed_font.clone();
    install_palette(accent::system().unwrap_or(FALLBACK_ACCENT), &fixed, cx);
}

/// The same, in every window there is.
pub fn renew_everywhere(cx: &mut App) {
    // Later: the window the change comes from is still in use.
    cx.defer(|cx| {
        renew(cx);
        for window in cx.windows() {
            let _ = window.update(cx, |_, window, cx| apply_mode(window, cx));
        }
    });
}

/// Switches to the appearance the settings pick, else to the system's.
pub fn apply_mode(window: &mut Window, cx: &mut App) {
    match cx.global::<Settings>().appearance {
        Appearance::Light => Theme::change(ThemeMode::Light, Some(window), cx),
        Appearance::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
        Appearance::System => Theme::sync_system_appearance(Some(window), cx),
    }
    #[cfg(target_os = "linux")]
    crate::webkit::dress(cx);
}

/// `accent` is `0xRRGGBB`; it replaces every `ACCENT` in the palette, alpha suffixes included. `fixed` is the font for code,
/// empty for the palette's own.
fn install_palette(accent: u32, fixed: &str, cx: &mut App) {
    let json = include_str!("../../assets/theme.json").replace("ACCENT", &format!("#{accent:06x}"));
    let set: ThemeSet = serde_json::from_str(&json).expect("assets/theme.json parses");
    let theme = Theme::global_mut(cx);
    for mut config in set.themes {
        if !fixed.is_empty() {
            config.mono_font_family = Some(fixed.to_string().into());
        }
        if config.mode.is_dark() {
            theme.dark_theme = Rc::new(config);
        } else {
            theme.light_theme = Rc::new(config);
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};

    #[gpui_kit::test]
    fn installs_the_rokartur_ui_palette_with_the_accent_as_the_selection(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let cx = cx.add_empty_window();
        cx.update(|window, cx| {
            super::install_palette(0x00ff00, "", cx);
            for (mode, background) in [(ThemeMode::Light, 0xffffff), (ThemeMode::Dark, 0x101010)] {
                Theme::change(mode, Some(window), cx);
                assert_eq!(cx.theme().background, gpui_kit::rgb(background).into());
                assert_eq!(cx.theme().selection, gpui_kit::rgba(0x00ff005c).into());
                assert_eq!(cx.theme().radius_lg, gpui_kit::px(12.));
                assert_eq!((cx.theme().font_family.as_ref(), cx.theme().mono_font_family.as_ref()), ("Inter", "JetBrains Mono"));
            }
            super::install_palette(0x00ff00, "Courier", cx);
            Theme::change(ThemeMode::Light, Some(window), cx);
            assert_eq!((cx.theme().font_family.as_ref(), cx.theme().mono_font_family.as_ref()), ("Inter", "Courier"));
        });
    }
}
