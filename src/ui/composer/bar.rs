//! The bars of the composer: what the text looks like, what goes along, and the button that sends it.

use betterletter_core::{Kind, Priority};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Selectable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Coming, Composer};
use crate::settings::{self, PictureSize, Settings};
use crate::ui::icons::AppIcon;
use crate::ui::rich::round;
use crate::ui::{self, CONTROL, Submenu as _, TEXT, Variant, motion};
use crate::{dates, keys, tr};

impl Composer {
    /// What the top bar holds while the composer has the pane.
    pub fn render_bar(&self, cx: &mut Context<Composer>) -> impl IntoElement + use<> {
        h_flex().flex_1().min_w_0().gap_0p5().child(div().flex_1().min_w_0().truncate().text_size(TEXT).font_semibold().child(self.title(cx))).when(!self.alone, |this| {
            this.child(
                ui::icon_button("pop-out", Variant::Ghost, IconName::ExternalLink, tr!("command.pop_out"))
                    .icon(AppIcon::PictureInPicture2)
                    .tooltip_with_action(tr!("command.pop_out"), &keys::PopOut, keys::IN_COMPOSER)
                    .on_click(cx.listener(|this, _, _, cx| this.pop_out(cx))),
            )
            .child(ui::icon_button("close-composer", Variant::Ghost, IconName::Close, tr!("compose.close")).on_click(cx.listener(|this, _, _, cx| this.close(cx))))
        })
    }

    /// The looks of the text: the bar the `Aa` button shows and hides.
    fn render_looks(&self, cx: &mut Context<Composer>) -> impl IntoElement + use<> {
        let picture = round("picture", AppIcon::Image, tr!("command.picture"), None).on_click(cx.listener(|this, _, window, cx| this.pick_files(true, window, cx)));
        let preview = round("preview", IconName::Eye, tr!("command.preview"), Some(&keys::TogglePreview)).selected(self.preview);
        let preview = preview.on_click(cx.listener(|this, _, window, cx| this.toggle_preview(window, cx)));
        let more = [picture.into_any_element(), div().flex_1().into_any_element(), preview.into_any_element()];
        self.text.update(cx, |rich, cx| rich.render_bar(more, cx)).px_2().pb_1()
    }

    fn render_more(&self, cx: &mut Context<Composer>) -> impl IntoElement + use<> {
        let composer = cx.weak_entity();
        let (plain, reply_to, priority, pictures, size) = (self.plain.get(), self.has_reply_to, self.draft.priority, self.has_pictures(), cx.global::<Settings>().picture_size);
        // The files of the message that is answered can go back along with the answer.
        let along: Vec<_> = self
            .draft
            .source
            .filter(|_| self.draft.kind == Kind::Reply)
            .and_then(|source| self.post.read(cx).engine.store().files(source).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|file| !file.inline)
            .collect();
        round("composer-more", IconName::Ellipsis, tr!("reader.more"), None).dropdown_menu_with_anchor(Anchor::BottomLeft, move |mut menu, window, cx| {
            let item = |label: SharedString, icon: Option<Icon>, run: fn(&mut Composer, &mut Window, &mut Context<Composer>)| {
                let composer = composer.clone();
                let item = PopupMenuItem::new(label);
                let item = if let Some(icon) = icon { item.icon(ui::in_menu(icon)) } else { item };
                item.on_click(move |_, window, cx| drop(composer.update(cx, |composer, cx| run(composer, window, cx))))
            };
            menu = menu
                .min_w(px(240.))
                .item(item(tr!("command.plain"), None, |this, window, cx| this.toggle_plain(window, cx)).checked(plain).action(Box::new(keys::TogglePlain)))
                .item(item(tr!("command.reply_to"), None, |this, window, cx| this.toggle_reply_to(window, cx)).checked(reply_to).action(Box::new(keys::ToggleReplyTo)));
            let whose = composer.clone();
            menu = menu.inner(IconName::CircleAlert, tr!("priority.name"), window, cx, move |mut menu, _, _| {
                for (choice, label) in [(Priority::High, tr!("priority.high")), (Priority::Normal, tr!("priority.normal")), (Priority::Low, tr!("priority.low"))] {
                    let composer = whose.clone();
                    menu = menu.item(PopupMenuItem::new(label).checked(choice == priority).on_click(move |_, _, cx| {
                        let _ = composer.update(cx, |composer, cx| {
                            composer.draft.priority = choice;
                            composer.touch(cx);
                        });
                    }));
                }
                menu
            });
            menu = menu
                .separator()
                .item(
                    item(tr!("command.paste_quoted"), Some(AppIcon::Quote.into()), |this, window, cx| this.text.update(cx, |rich, cx| rich.paste_quoted(window, cx)))
                        .action(Box::new(keys::PasteQuoted)),
                )
                .item(item(tr!("command.append"), Some(AppIcon::Mails.into()), |this, _, cx| this.enclose(crate::windows::chosen_messages(cx), cx)).action(Box::new(keys::AppendMessages)));
            if !along.is_empty() {
                let (composer, along) = (composer.clone(), along.clone());
                menu = menu.item(PopupMenuItem::new(tr!("compose.original_files", count = along.len())).icon(ui::in_menu(AppIcon::Paperclip)).on_click(move |_, _, cx| {
                    let along = along.clone();
                    let _ = composer.update(cx, |composer, cx| {
                        for file in along {
                            composer.bring(Coming::File(file), cx);
                        }
                    });
                }));
            }
            if pictures {
                let whose = composer.clone();
                menu = menu.inner(AppIcon::Image, tr!("compose.picture_size"), window, cx, move |mut menu, _, _| {
                    for choice in PictureSize::ALL {
                        let composer = whose.clone();
                        menu = menu.item(PopupMenuItem::new(settings::picture_size_name(choice)).checked(choice == size).on_click(move |_, _, cx| {
                            // The next message begins with what was chosen last.
                            settings::change(cx, |settings| settings.picture_size = choice);
                            let _ = composer.update(cx, |composer, _| composer.shrunk = false);
                        }));
                    }
                    menu
                });
            }
            menu
        })
    }

    pub(super) fn render_toolbar(&self, window: &mut Window, cx: &mut Context<Composer>) -> impl IntoElement + use<> {
        let redirect = self.is_redirect();
        let open = cx.global::<Settings>().looks;
        let looks = self.render_looks(cx);
        let looks = motion::folded("looks-fold", open && !redirect && !self.plain.get(), looks, window, cx);
        let more = (!redirect).then(|| self.render_more(cx));
        let composer = cx.weak_entity();
        let later = round("send-later", AppIcon::CalendarClock, tr!("command.send_later"), Some(&keys::SendLater)).dropdown_menu_with_anchor(Anchor::BottomRight, move |mut menu, _, _| {
            let now = dates::now();
            menu = menu.label(tr!("compose.send_when"));
            for (name, at) in dates::later(&now) {
                let composer = composer.clone();
                menu = menu.item(ui::timed(name, dates::long(at, &now).into()).on_click(move |_, window, cx| {
                    let _ = composer.update(cx, |composer, cx| composer.send_at(Some(at), window, cx));
                }));
            }
            let composer = composer.clone();
            menu.separator().item(
                PopupMenuItem::new(tr!("later.other"))
                    .icon(ui::in_menu(AppIcon::CalendarClock))
                    .on_click(move |_, window, cx| drop(composer.update(cx, |composer, cx| composer.send_later(window, cx)))),
            )
        });
        let theme = cx.theme();
        let nobody = [&self.to, &self.cc, &self.bcc].iter().all(|field| field.read(cx).addresses().is_empty());
        let send = ui::icon_button("send", Variant::Primary, IconName::ArrowUp, tr!("command.send"))
            .rounded_full()
            .size(CONTROL)
            .tooltip_with_action(tr!("command.send"), &keys::Send, keys::IN_COMPOSER)
            .when(nobody, |button| button.bg(theme.muted).text_color(theme.muted_foreground))
            .loading(self.waiting)
            .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)));
        let state = if self.saving {
            Some(tr!("compose.saving"))
        } else if self.draft.id > 0 && !self.changed {
            Some(tr!("compose.saved"))
        } else {
            None
        };
        let words = motion::last("last-warning", self.warning.clone(), window, cx).unwrap_or_default();
        let theme = cx.theme();
        let warning = h_flex().id("warning").px(px(14.)).pb_2().gap_1p5().text_xs().text_color(theme.warning).child(Icon::new(IconName::TriangleAlert).size_3p5()).child(words);
        let warning = motion::folded("warning-fold", self.warning.is_some(), warning.when(self.warning.is_some(), |this| this.role(gpui_kit::Role::Alert)), window, cx);
        let theme = cx.theme();
        let row = h_flex()
            .flex_none()
            .gap_1()
            .px_2()
            .pb_2()
            .when(!redirect, |this| {
                this.child(round("attach", AppIcon::Paperclip, tr!("command.attach"), Some(&keys::AttachFiles)).on_click(cx.listener(|this, _, window, cx| this.pick_files(false, window, cx))))
                    .when(!self.plain.get(), |this| {
                        this.child(round("toggle-looks", AppIcon::Type, tr!("compose.looks"), None).selected(open).on_click(|_, _, cx| settings::change(cx, |settings| settings.looks ^= true)))
                    })
                    // Only macOS lets an app ask for its panel.
                    .when(cfg!(target_os = "macos"), |this| {
                        this.child(
                            round("emoji", AppIcon::FaceSlightlySmiling, tr!("command.emoji"), Some(&keys::InsertEmoji)).on_click(cx.listener(|this, _, window, cx| this.pick_emoji(window, cx))),
                        )
                    })
            })
            .children(more)
            .child(div().flex_1().min_w_0().px_2().truncate().text_xs().text_right().text_color(theme.muted_foreground).children(state))
            .child(round("discard", AppIcon::Trash, tr!("command.discard"), Some(&keys::DiscardDraft)).on_click(cx.listener(|this, _, window, cx| this.discard(window, cx))))
            .when(!self.whole, |this| {
                this.child(round("pop-out-inline", AppIcon::PictureInPicture2, tr!("command.pop_out"), Some(&keys::PopOut)).on_click(cx.listener(|this, _, _, cx| this.pop_out(cx))))
            })
            .child(later)
            .child(send);
        v_flex().flex_none().children(warning).children(looks).child(row)
    }
}
