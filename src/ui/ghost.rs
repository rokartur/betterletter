//! What hangs on the pointer while something is dragged.

use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex};
use gpui_kit::*;

use super::{TEXT, floating_shadow};

/// Where it stands beside the pointer, so that what is under that stays in view.
const BESIDE: Point<Pixels> = Point { x: px(12.), y: px(12.) };

pub struct Ghost {
    icon: Option<Icon>,
    name: SharedString,
    grip: Point<Pixels>,
}

impl Ghost {
    /// `grip` is where in the thing the drag took hold of it.
    pub fn new(icon: Option<Icon>, name: impl Into<SharedString>, grip: Point<Pixels>, cx: &mut App) -> Entity<Ghost> {
        let name = name.into();
        cx.new(|_| Ghost { icon, name, grip })
    }
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Ghost>) -> impl IntoElement {
        let theme = cx.theme();
        // It is drawn outside of the window's own content, and gets nothing of how that writes.
        div().pl(self.grip.x + BESIDE.x).pt(self.grip.y + BESIDE.y).child(
            h_flex()
                .gap_2()
                .px_2p5()
                .py_1p5()
                .max_w(px(260.))
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .shadow(floating_shadow(cx))
                .font_family(theme.font_family.clone())
                .text_size(TEXT)
                .text_color(theme.popover_foreground)
                .children(self.icon.clone().map(|icon| icon.with_size(px(16.)).flex_none()))
                .child(div().min_w_0().truncate().child(self.name.clone())),
        )
    }
}
