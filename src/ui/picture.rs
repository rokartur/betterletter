//! A picture from a file, in its own proportions.

use std::path::PathBuf;

use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::{ActiveTheme as _, Icon, v_flex};
use gpui_kit::*;

use super::icons::AppIcon;
use super::motion;

/// As large as the picture is unless that is more than `most`. GPUI crops what only has its largest sides given. It has
/// its place from the first frame on and fades into it once it is read.
#[derive(IntoElement)]
pub struct Picture {
    path: PathBuf,
    most: Size<Pixels>,
}

impl Picture {
    pub fn new(path: impl Into<PathBuf>, most: Size<Pixels>) -> Picture {
        Picture { path: path.into(), most }
    }
}

/// The size a picture of `own` size is drawn at.
pub fn fitted(own: Size<f32>, most: Size<Pixels>) -> Size<Pixels> {
    let scale = (f32::from(most.width) / own.width).min(f32::from(most.height) / own.height).min(1.);
    own.map(|side| px(side * scale))
}

impl RenderOnce for Picture {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = ElementId::from(SharedString::from(self.path.to_string_lossy().into_owned()));
        let read = window.use_asset::<ImgResourceLoader>(&Resource::Path(self.path.clone().into()), cx);
        // The head of the file says how large the picture is long before all of it is read.
        let said = window.use_keyed_state(id.clone(), cx, |_, _| imagesize::size(&self.path).ok().map(|said| size(said.width.max(1) as f32, said.height.max(1) as f32)));
        let said = *said.read(cx);
        let here = motion::presence(ElementId::NamedChild(id.into(), "here".into()), read.is_some(), window, cx);
        let theme = cx.theme();
        let (radius, border, muted) = (theme.radius, theme.border, theme.muted_foreground);
        let frame = |size: Size<Pixels>| div().relative().w(size.width).h(size.height).rounded(radius).border_1().border_color(border).overflow_hidden();
        match read {
            Some(Ok(picture)) => {
                let own = picture.size(0).map(|side| i32::from(side).max(1) as f32);
                frame(fitted(own, self.most)).child(img(self.path).size_full().opacity(here)).into_any_element()
            }
            // Not every picture can be drawn here; the click on it still opens it.
            Some(Err(_)) => {
                frame(size(px(120.), px(120.))).child(v_flex().size_full().items_center().justify_center().opacity(here).child(Icon::new(AppIcon::Image).size_6().text_color(muted))).into_any_element()
            }
            None => frame(said.map_or(size(px(240.), px(160.)), |said| fitted(said, self.most))).child(Skeleton::new().size_full()).into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{px, size};

    #[test]
    fn a_picture_is_never_drawn_larger_than_it_is() {
        let most = size(px(400.), px(300.));
        assert_eq!(super::fitted(size(200., 100.), most), size(px(200.), px(100.)));
        assert_eq!(super::fitted(size(800., 200.), most), size(px(400.), px(100.)));
        assert_eq!(super::fitted(size(300., 900.), most), size(px(100.), px(300.)));
    }
}
