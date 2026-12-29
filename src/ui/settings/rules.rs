//! The list of rules: their order, which of them are on, and the way to each.

use betterletter_core::engine::Event;
use betterletter_core::{Rule, RuleId};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, IconName, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::errors::explain;
use crate::post::{Post, account_name, folder_name};
use crate::tr;
use crate::ui::icons::AppIcon;
use crate::ui::motion::{self, Reveal};
use crate::ui::rules::{edit, summary};
use crate::ui::{self, EmptyState, Ghost, TEXT, Variant, reordered};

pub struct RuleList {
    post: Entity<Post>,
    rules: Vec<Rule>,
    _news: Subscription,
}

/// A rule on its way to another place in the order.
struct Moved(RuleId);

impl RuleList {
    pub fn new(cx: &mut Context<RuleList>) -> RuleList {
        let post = Post::of(cx);
        let news = cx.subscribe(&post, |this: &mut RuleList, _, event: &Event, cx| {
            if let Event::Marks = event {
                this.reload(cx);
            }
        });
        let mut list = RuleList { post, rules: Vec::new(), _news: news };
        list.reload(cx);
        list
    }

    fn reload(&mut self, cx: &mut Context<RuleList>) {
        self.rules = self.post.read(cx).engine.store().rules().unwrap_or_default();
        cx.notify();
    }

    /// Does something with the rules, and says so when it did not work.
    fn with_engine(&mut self, window: &mut Window, cx: &mut Context<RuleList>, run: impl FnOnce(&betterletter_core::engine::Engine) -> betterletter_core::Result<()>) {
        if let Err(error) = run(&self.post.read(cx).engine) {
            window.push_notification(Notification::error(explain(&error)), cx);
        }
        self.reload(cx);
    }

    fn copy(&mut self, rule: &Rule, window: &mut Window, cx: &mut Context<RuleList>) {
        let mut twin = Rule { id: 0, name: tr!("settings.rule_copy", name = rule.name).to_string(), ..rule.clone() };
        let after = rule.id;
        self.with_engine(window, cx, |engine| {
            engine.save_rule(&mut twin)?;
            let mut order: Vec<RuleId> = engine.store().rules()?.iter().map(|rule| rule.id).filter(|id| *id != twin.id).collect();
            let at = order.iter().position(|id| *id == after).map_or(order.len(), |at| at + 1);
            order.insert(at, twin.id);
            engine.order_rules(&order)
        });
    }

    fn remove(&mut self, rule: Rule, window: &mut Window, cx: &mut Context<RuleList>) {
        let id = rule.id;
        let order: Vec<RuleId> = self.rules.iter().map(|rule| rule.id).collect();
        self.with_engine(window, cx, |engine| engine.remove_rule(id));
        let list = cx.weak_entity();
        // It comes back where it was.
        let note = Notification::new().id::<Moved>().message(tr!("settings.rule_removed", name = rule.name)).action(move |_, _, _| {
            let (list, rule, order) = (list.clone(), rule.clone(), order.clone());
            ui::button("undo", Variant::Secondary, tr!("command.undo")).h(px(28.)).on_click(move |_, window, cx| {
                let _ = list.update(cx, |list, cx| {
                    let mut back = Rule { id: 0, ..rule.clone() };
                    let order = order.clone();
                    list.with_engine(window, cx, |engine| {
                        engine.save_rule(&mut back)?;
                        engine.order_rules(&order.iter().map(|id| if *id == rule.id { back.id } else { *id }).collect::<Vec<_>>())
                    });
                });
                window.remove_notification::<Moved>(cx);
            })
        });
        window.push_notification(note, cx);
    }

    fn put(&mut self, moved: RuleId, on: RuleId, window: &mut Window, cx: &mut Context<RuleList>) {
        let order = reordered(self.rules.iter().map(|rule| rule.id).collect(), moved, Some(on));
        self.with_engine(window, cx, |engine| engine.order_rules(&order));
    }

    fn render_rule(&self, rule: &Rule, cx: &mut Context<RuleList>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.accent.opacity(0.5));
        let id = rule.id;
        let name = SharedString::from(rule.name.clone());
        let dragged = name.clone();
        let (own, twin, gone) = (rule.clone(), rule.clone(), rule.clone());
        let post = self.post.read(cx);
        let does = summary(rule, |folder| {
            let folder = post.folder(folder)?;
            let account = post.account(folder.account)?;
            Some(if post.known.len() > 1 { format!("{} – {}", folder_name(folder), account_name(account)) } else { folder_name(folder) })
        });
        let whether = Checkbox::new(("rule-on", id as u64)).checked(!rule.off).accessibility_label(name.clone()).on_click(cx.listener(move |this, on: &bool, window, cx| {
            let mut rule = Rule { off: !on, ..own.clone() };
            this.with_engine(window, cx, |engine| engine.save_rule(&mut rule));
        }));
        h_flex()
            .id(("rule", id as u64))
            .test_support()
            .gap_2p5()
            .px_2()
            .py_1p5()
            .rounded(theme.radius)
            .hover(move |this| this.bg(hover))
            .on_click(cx.listener(move |_, event: &ClickEvent, window, cx| {
                if event.click_count() == 2 {
                    edit(Some(id), window, cx);
                }
            }))
            .on_drag(Moved(id), move |_, grip, _, cx| Ghost::new(Some(AppIcon::ListChecks.into()), dragged.clone(), grip, cx))
            .drag_over::<Moved>(|style, _, _, cx| style.bg(cx.theme().foreground.opacity(0.12)))
            .on_drop(cx.listener(move |this, moved: &Moved, window, cx| this.put(moved.0, id, window, cx)))
            .child(whether)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .when(rule.off, |this| this.opacity(0.6))
                    .child(div().truncate().font_medium().child(name))
                    .child(div().truncate().text_xs().text_color(muted).child(SharedString::from(does))),
            )
            .child(
                ui::icon_button(("edit-rule", id as u64), Variant::Ghost, IconName::Settings2, tr!("settings.rule_edit"))
                    .icon(AppIcon::Pencil)
                    .on_click(move |_, window, cx| edit(Some(id), window, cx)),
            )
            .child(
                ui::icon_button(("copy-rule", id as u64), Variant::Ghost, IconName::Copy, tr!("settings.rule_duplicate"))
                    .on_click(cx.listener(move |this, _, window, cx| this.copy(&twin, window, cx))),
            )
            .child(
                ui::icon_button(("remove-rule", id as u64), Variant::Ghost, AppIcon::Trash, tr!("settings.rule_remove"))
                    .on_click(cx.listener(move |this, _, window, cx| this.remove(gone.clone(), window, cx))),
            )
    }
}

impl Render for RuleList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<RuleList>) -> impl IntoElement {
        let rules = self.rules.iter().map(|rule| (("rule", rule.id as u64).into(), rule.clone())).collect();
        let rows: Vec<Reveal> = motion::kept("rules", rules, window, cx)
            .into_iter()
            .map(|row| {
                let look = self.render_rule(&row.thing, cx);
                row.show(Axis::Vertical, look)
            })
            .collect();
        let none = rows.is_empty().then(|| {
            let add = ui::button("first-rule", Variant::Secondary, tr!("settings.rule_add")).icon(IconName::Plus).on_click(|_, window, cx| edit(None, window, cx));
            let empty = div().w_full().child(EmptyState::new("no-rules", AppIcon::ListChecks, tr!("settings.rules_none")).description(tr!("settings.rules_none_hint")).child(add));
            ui::appear("no-rules", empty, cx)
        });
        v_flex().w_full().text_size(TEXT).children(rows).children(none)
    }
}
