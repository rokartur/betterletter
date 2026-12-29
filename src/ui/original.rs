//! A message in the looks its writer gave it, in a window of its own. Nothing in the page runs, and it loads nothing but
//! the pictures it may: its HTML was cleaned (`html::clean`), its JavaScript is off, and `Paper` gives it a content policy.

use betterletter_core::MessageId;
use betterletter_core::engine::Engine;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, TitleBar, h_flex, v_flex};
use gpui_kit::*;
use gpui_webview::WebView;
use wry::{NewWindowResponse, WebViewBuilder};

use crate::errors::explain;
use crate::paper::Paper;
use crate::ui::{self, BAR, TEXT, Variant};
use crate::{files, keys, tr, windows};

struct Original {
    engine: Engine,
    message: MessageId,
    title: SharedString,
    /// None where there are no web views, as in tests.
    view: Option<Entity<WebView>>,
    /// Pictures from the network wait for the user.
    withheld: bool,
    failure: Option<SharedString>,
    _clicks: Task<()>,
}

/// `pictures` lets those from the network come at once.
pub fn open(engine: Engine, message: MessageId, subject: String, pictures: bool, cx: &mut App) {
    let title: SharedString = if subject.is_empty() { tr!("list.no_subject") } else { subject.into() };
    // No web view goes into a window of Wayland, so there it has a window of GTK's.
    #[cfg(target_os = "linux")]
    if !cfg!(any(test, feature = "driver")) {
        return crate::webkit::show(engine, message, title.to_string(), pictures, cx);
    }
    let build = {
        let title = title.clone();
        move |window: &mut Window, cx: &mut App| {
            cx.new(|cx| {
                let mut original = Original::new(engine, message, title, window, cx);
                original.load(pictures, cx);
                original
            })
        }
    };
    windows::open_one(format!("original:{message}"), title, size(px(820.), px(760.)), cx, build, |_, _, _| {});
}

impl Original {
    fn new(engine: Engine, message: MessageId, title: SharedString, window: &mut Window, cx: &mut Context<Original>) -> Original {
        let (click, clicked) = async_channel::unbounded::<String>();
        let again = click.clone();
        let builder = WebViewBuilder::new()
            .with_incognito(true)
            .with_javascript_disabled()
            // The page itself is `about:blank`, also where a link leads to another part of it.
            .with_navigation_handler(move |url| {
                let own = url.starts_with("about:");
                if !own {
                    let _ = click.try_send(url);
                }
                own
            })
            .with_new_window_req_handler(move |url, _| {
                let _ = again.try_send(url);
                NewWindowResponse::Deny
            });
        let (view, failure) = match WebView::build(builder, window, cx) {
            Ok(view) => (Some(cx.new(|_| view)), None),
            Err(error) => (None, Some(error.to_string().into())),
        };
        let clicks = cx.spawn(async move |_, cx| {
            while let Ok(address) = clicked.recv().await {
                cx.update(|cx| follow(&address, cx));
            }
        });
        Original { engine, message, title, view, withheld: false, failure, _clicks: clicks }
    }

    fn load(&mut self, pictures: bool, cx: &mut Context<Original>) {
        let (engine, message) = (self.engine.clone(), self.message);
        let made = cx.background_spawn(async move { Paper::of(&engine, &[message], pictures) });
        cx.spawn(async move |this, cx| {
            let made = made.await;
            let _ = this.update(cx, |this, cx| {
                match made {
                    Ok(paper) => {
                        this.withheld = paper.remote && !pictures;
                        if let Some(view) = &this.view {
                            this.failure = view.read(cx).raw().load_html(&paper.html).err().map(|error| error.to_string().into());
                        }
                    }
                    Err(error) => this.failure = Some(explain(&error).into()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// Opens what a link in a message leads to.
pub fn follow(address: &str, cx: &mut App) {
    if address.get(..7).is_some_and(|scheme| scheme.eq_ignore_ascii_case("mailto:")) {
        let address = address.to_string();
        windows::with_main(cx, move |app, window, cx| app.open_link(&address, window, cx));
    } else {
        files::browse(address, cx);
    }
}

impl Render for Original {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Original>) -> impl IntoElement {
        let show = self.withheld.then(|| {
            ui::button("show-pictures", Variant::Secondary, tr!("reader.show_pictures")).h(px(28.)).tooltip(tr!("reader.pictures_withheld")).on_click(cx.listener(|this, _, _, cx| this.load(true, cx)))
        });
        let theme = cx.theme();
        let title = div().flex_1().min_w_0().truncate().text_size(TEXT).font_semibold().child(self.title.clone());
        v_flex()
            .size_full()
            .bg(theme.background)
            .on_action(|_: &keys::CloseWindow, window, _| window.remove_window())
            .child(TitleBar::new().h(BAR).pr(ui::bar_end(cx)).border_0().bg(theme.background).child(h_flex().flex_1().min_w_0().gap_2().child(title).children(show)))
            .children(self.failure.clone().map(|failure| div().px_4().pb_2().text_xs().text_color(theme.danger).child(failure)))
            .child(div().flex_1().min_h_0().w_full().children(self.view.clone()))
    }
}
