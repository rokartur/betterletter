//! The connection doctor: signs in at each server of each account just as the app does, and says what happened.

use std::time::Duration;

use betterletter_core::engine::Side;
use betterletter_core::{Account, Error};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::errors::{explain, in_short};
use crate::post::Post;
use crate::ui::accounts::server_text;
use crate::ui::activity::{page, row, section};
use crate::ui::icons::AppIcon;
use crate::ui::{self, Alert, Tone, Variant};
use crate::{tr, windows};

enum Finding {
    Asking,
    /// How long the whole sign-in took.
    Fine(Duration),
    Trouble(Error),
}

struct Doctor {
    /// The accounts with what was found at the incoming and at the outgoing server.
    accounts: Vec<(Account, [Finding; 2])>,
    /// Grows with every round, so that the answers of an old one are not taken for this one's.
    round: usize,
}

const SIDES: [Side; 2] = [Side::Incoming, Side::Outgoing];

impl Doctor {
    fn new(cx: &mut Context<Doctor>) -> Doctor {
        let mut doctor = Doctor { accounts: Vec::new(), round: 0 };
        doctor.ask(cx);
        doctor
    }

    fn is_asking(&self) -> bool {
        self.accounts.iter().flat_map(|(_, findings)| findings).any(|finding| matches!(finding, Finding::Asking))
    }

    fn ask(&mut self, cx: &mut Context<Doctor>) {
        let post = Post::of(cx);
        self.accounts = post.read(cx).accounts.iter().map(|account| (account.clone(), [Finding::Asking, Finding::Asking])).collect();
        self.round += 1;
        let (engine, round) = (post.read(cx).engine.clone(), self.round);
        for at in 0..self.accounts.len() {
            for (which, side) in SIDES.into_iter().enumerate() {
                let (engine, account) = (engine.clone(), self.accounts[at].0.clone());
                let asked = cx.background_spawn(async move { engine.try_server(&account, side) });
                cx.spawn(async move |this, cx| {
                    let said = asked.await;
                    let _ = this.update(cx, |this, cx| {
                        if this.round == round {
                            this.accounts[at].1[which] = said.map_or_else(Finding::Trouble, Finding::Fine);
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    fn render_server(&self, at: usize, which: usize, cx: &mut Context<Doctor>) -> AnyElement {
        let (account, findings) = &self.accounts[at];
        let theme = cx.theme();
        let (icon, name, server) = match SIDES[which] {
            Side::Incoming => (AppIcon::Download, tr!("account.incoming"), &account.imap),
            Side::Outgoing => (AppIcon::Send, tr!("account.outgoing"), &account.smtp),
        };
        let (mark, said) = match &findings[which] {
            Finding::Asking => (Spinner::new().small().into_any_element(), None),
            Finding::Fine(took) => (
                h_flex()
                    .gap_1p5()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(tr!("doctor.took", ms = took.as_millis().max(1)))
                    .child(Icon::new(IconName::CircleCheck).size_4().text_color(theme.success))
                    .into_any_element(),
                None,
            ),
            Finding::Trouble(error) => (Icon::new(IconName::CircleX).size_4().text_color(theme.danger).into_any_element(), Some((explain(error), in_short(error)))),
        };
        let about = v_flex().gap_1().child(server_text(server)).when_some(said, |this, (said, own)| {
            // The words of the system or the server say more to those who know them.
            this.child(div().text_color(theme.danger).child(said.clone())).when(!said.contains(&own), |this| this.child(own))
        });
        row(("server", at * 2 + which), icon, name, about, cx).child(div().flex_none().pt_0p5().child(mark)).into_any_element()
    }
}

impl Render for Doctor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Doctor>) -> impl IntoElement {
        let asking = self.is_asking();
        let troubles = self.accounts.iter().filter(|(_, findings)| findings.iter().any(|finding| matches!(finding, Finding::Trouble(_)))).count();
        let summary = match (asking, troubles) {
            (true, _) => Alert::new("summary", Tone::Info, tr!("doctor.asking")).icon(Spinner::new().small()),
            (false, 0) => Alert::new("summary", Tone::Neutral, tr!("doctor.fine")).icon(Icon::new(IconName::CircleCheck).size_4().text_color(cx.theme().success)),
            (false, count) => Alert::new("summary", Tone::Warning, tr!("doctor.trouble", count = count)),
        };
        let sections: Vec<Div> = (0..self.accounts.len())
            .map(|at| {
                let id = self.accounts[at].0.id;
                let trouble = self.accounts[at].1.iter().any(|finding| matches!(finding, Finding::Trouble(_)));
                let mut rows: Vec<AnyElement> = (0..2).map(|which| self.render_server(at, which, cx)).collect();
                if trouble {
                    rows.push(
                        h_flex()
                            .py_2p5()
                            .justify_end()
                            .child(ui::button(("fix", id as u64), Variant::Secondary, tr!("sidebar.fix")).h(px(28.)).on_click(move |_, _, cx| ui::accounts::fix(id, cx)))
                            .into_any_element(),
                    );
                }
                section(self.accounts[at].0.title().to_string().into(), rows, cx)
            })
            .collect();
        let again = ui::button("ask-again", Variant::Secondary, tr!("doctor.again")).h(px(28.)).disabled(asking).on_click(cx.listener(|this, _, _, cx| this.ask(cx)));
        let body = v_flex().id("doctor").test_support().gap_5().child(summary).children(sections);
        page(tr!("command.connection"), vec![again.into_any_element()], body, cx)
    }
}

pub fn open(cx: &mut App) {
    windows::open_one(
        "doctor",
        tr!("command.connection"),
        size(px(540.), px(560.)),
        cx,
        |_, cx| cx.new(Doctor::new),
        |doctor, _, cx| {
            if !doctor.is_asking() {
                doctor.ask(cx);
            }
        },
    );
}
