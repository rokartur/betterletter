//! What there is to know of an account: how it is doing, where its mail is, how much room that takes, what is in it.

use betterletter_core::engine::Event;
use betterletter_core::{Account, AccountId, Folder, Protocol, Role as Purpose, Security, Server};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rust_i18n::t;

use crate::files::size_text;
use crate::post::{Post, account_name, folder_name};
use crate::tr;
use crate::ui::activity::render_status;
use crate::ui::sidebar::{icon_of, nested};
use crate::ui::{self, TEXT, Variant};

struct Info {
    post: Entity<Post>,
    id: AccountId,
    /// None until the server answered; Some(None) when it does not count.
    room: Option<Option<(u64, u64)>>,
    _news: Vec<Subscription>,
}

/// `imap.example.com, port 993, TLS`.
pub fn server_text(server: &Server) -> String {
    let security = match server.security {
        Security::Tls => "TLS".to_string(),
        Security::StartTls => "STARTTLS".to_string(),
        Security::Plain => t!("account.unencrypted").to_string(),
    };
    t!("account.server_text", host = server.host, port = server.port, security = security).to_string()
}

impl Info {
    fn new(id: AccountId, cx: &mut Context<Info>) -> Info {
        let post = Post::of(cx);
        let news = vec![
            cx.observe(&post, |_, _, cx| cx.notify()),
            cx.subscribe(&post, |this: &mut Info, _, event: &Event, cx| {
                if let Event::Usage(id, room) = event
                    && *id == this.id
                {
                    this.room = Some(*room);
                    cx.notify();
                }
            }),
        ];
        post.read(cx).engine.fetch_usage(id);
        Info { post, id, room: None, _news: news }
    }

    fn render_room(&self, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        match self.room {
            None => div().text_color(muted).child(tr!("info.asking")).into_any_element(),
            Some(None) => div().text_color(muted).child(tr!("info.no_room")).into_any_element(),
            Some(Some((used, 0))) => div().child(size_text(used)).into_any_element(),
            Some(Some((used, limit))) => {
                let share = (used as f64 / limit as f64 * 100.).min(100.) as f32;
                v_flex().gap_1p5().child(tr!("info.room", used = size_text(used), limit = size_text(limit), share = format!("{share:.0}"))).child(Progress::new("room").value(share)).into_any_element()
            }
        }
    }

    fn render_folder(&self, folder: &Folder, depth: usize, cx: &App) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        h_flex()
            .h(px(28.))
            .gap_2()
            .pl(px(14. * depth as f32))
            .child(icon_of(folder.role).size_4().flex_none().text_color(muted))
            .child(div().flex_1().min_w_0().truncate().child(folder_name(folder)))
            .when(folder.unread > 0, |this| this.child(div().flex_none().text_xs().child(tr!("info.unread", count = folder.unread))))
            .child(div().flex_none().w(px(72.)).text_right().text_xs().text_color(muted).child(folder.total.to_string()))
    }
}

fn line(name: SharedString, value: impl IntoElement, cx: &App) -> Div {
    h_flex().items_start().gap_3().child(div().flex_none().w(px(116.)).text_color(cx.theme().muted_foreground).child(name)).child(div().flex_1().min_w_0().child(value))
}

impl Render for Info {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Info>) -> impl IntoElement {
        let post = self.post.read(cx);
        let Some(account) = post.account(self.id).cloned() else { return div().into_any_element() };
        let status = post.status(self.id);
        let folders: Vec<&Folder> = post.folders.iter().filter(|folder| folder.account == self.id && folder.role != Some(Purpose::View)).collect();
        let rows: Vec<_> = nested(&folders).into_iter().map(|(folder, over)| self.render_folder(folder, over.len(), cx)).collect();
        let Account { protocol, imap, smtp, .. } = &account;
        let incoming = if *protocol == Protocol::Pop { tr!("info.incoming_pop") } else { tr!("info.incoming") };
        let addresses = account.identities().iter().map(|address| address.email.clone()).collect::<Vec<_>>().join(", ");
        v_flex()
            .id("account-info")
            .test_support()
            .gap_3()
            .text_size(TEXT)
            .when(!account.is_local(), |this| {
                this.child(line(tr!("info.status"), if account.off { div().child(tr!("status.off")).into_any_element() } else { render_status(&status, cx).into_any_element() }, cx))
                    .child(line(tr!("info.address"), addresses, cx))
                    .child(line(incoming, server_text(imap), cx))
                    .child(line(tr!("info.outgoing"), server_text(smtp), cx))
                    .when(*protocol == Protocol::Imap && !account.off, |this| this.child(line(tr!("info.storage"), self.render_room(cx), cx)))
            })
            .child(
                v_flex()
                    .gap_1()
                    .child(h_flex().child(div().flex_1().font_semibold().child(tr!("info.mailboxes"))).child(div().text_xs().text_color(cx.theme().muted_foreground).child(tr!("info.here"))))
                    .child(div().id("info-folders").max_h(px(240.)).overflow_y_scroll().child(v_flex().children(rows))),
            )
            .into_any_element()
    }
}

/// Opens the dialog with all of it.
pub fn open(id: AccountId, window: &mut Window, cx: &mut App) {
    let Some(account) = Post::of(cx).read(cx).account(id).cloned() else { return };
    let title: SharedString = account_name(&account).into();
    let info = cx.new(|cx| Info::new(id, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        let settings = ui::button("account-settings", Variant::Secondary, tr!("sidebar.account_settings")).on_click(move |_, window, cx| {
            window.close_dialog(cx);
            ui::settings::open(ui::settings::Page::Account(id), cx);
        });
        ui::dialog(dialog, &title, px(520.), cx)
            .child(info.clone())
            .footer(DialogFooter::new().child(settings).child(ui::button("ok", Variant::Primary, tr!("dialog.done")).on_click(|_, window, cx| window.close_dialog(cx))))
    });
}
