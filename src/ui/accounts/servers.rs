//! The servers of an account as fields: found by the app, or typed by the user.

use betterletter_core::{Protocol, Security, Server};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::*;

use super::field;
use crate::tr;
use crate::ui::choice::{Pick, choice};
use crate::ui::{self, CONTROL, TEXT};

/// Enter in one of the fields: the form goes on.
pub struct Entered;

/// The fields on the right stand under each other.
const RIGHT: Pixels = px(116.);

/// The fields of one server.
struct Fields {
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    security: Security,
}

impl Fields {
    fn set(&mut self, server: &Server, window: &mut Window, cx: &mut Context<ServerFields>) {
        self.security = server.security;
        for (field, text) in [(&self.host, server.host.clone()), (&self.port, if server.port == 0 { String::new() } else { server.port.to_string() }), (&self.user, server.user.clone())] {
            field.update(cx, |field, cx| field.set_value(text, window, cx));
        }
    }

    /// None when the host or the port is missing.
    fn read(&self, cx: &App) -> Option<Server> {
        let text = |field: &Entity<InputState>| field.read(cx).value().trim().to_string();
        let (host, port) = (text(&self.host), text(&self.port).parse().ok().filter(|port| *port > 0)?);
        (!host.is_empty() && !host.contains(char::is_whitespace)).then(|| Server { host, port, security: self.security, user: text(&self.user) })
    }
}

pub struct ServerFields {
    protocol: Protocol,
    /// An account that is here already keeps its kind of server.
    settled: bool,
    incoming: Fields,
    outgoing: Fields,
    _events: Vec<Subscription>,
}

impl EventEmitter<Entered> for ServerFields {}

/// The usual port of a kind of server; `None` stands for the outgoing one.
fn port(protocol: Option<Protocol>, security: Security) -> u16 {
    match (protocol, security) {
        (Some(Protocol::Imap), Security::Tls) => 993,
        (Some(Protocol::Imap), _) => 143,
        (Some(Protocol::Pop), Security::Tls) => 995,
        (Some(Protocol::Pop), _) => 110,
        (None, Security::Tls) => 465,
        (None, _) => 587,
    }
}

/// `imap.example.com` as the POP server is mostly called, and the other way round.
fn host(host: &str, protocol: Protocol) -> String {
    let (from, to) = match protocol {
        Protocol::Imap => ("pop.", "imap."),
        Protocol::Pop => ("imap.", "pop."),
    };
    host.strip_prefix(from).map_or_else(|| host.to_string(), |rest| format!("{to}{rest}"))
}

impl ServerFields {
    pub fn new(settled: bool, window: &mut Window, cx: &mut Context<ServerFields>) -> ServerFields {
        let mut events = Vec::new();
        let mut fields = |cx: &mut Context<ServerFields>| {
            let mut input = |hint: SharedString, cx: &mut Context<ServerFields>| {
                let state = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
                events.push(cx.subscribe(&state, |_, _, event: &InputEvent, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        cx.emit(Entered);
                    }
                }));
                state
            };
            Fields { host: input(tr!("account.host_hint"), cx), port: input("".into(), cx), user: input(tr!("account.user_hint"), cx), security: Security::Tls }
        };
        let (incoming, outgoing) = (fields(cx), fields(cx));
        ServerFields { protocol: Protocol::Imap, settled, incoming, outgoing, _events: events }
    }

    pub fn set(&mut self, protocol: Protocol, incoming: &Server, outgoing: &Server, window: &mut Window, cx: &mut Context<ServerFields>) {
        self.protocol = protocol;
        self.incoming.set(incoming, window, cx);
        self.outgoing.set(outgoing, window, cx);
        cx.notify();
    }

    /// The user name at both servers, where it is not the address.
    pub fn set_user(&mut self, user: &str, window: &mut Window, cx: &mut Context<ServerFields>) {
        for field in [&self.incoming.user, &self.outgoing.user] {
            field.update(cx, |field, cx| field.set_value(user.to_string(), window, cx));
        }
    }

    /// How mail comes in, from where, and where it goes out; None while a host or a port is missing.
    pub fn read(&self, cx: &App) -> Option<(Protocol, Server, Server)> {
        Some((self.protocol, self.incoming.read(cx)?, self.outgoing.read(cx)?))
    }

    fn set_protocol(&mut self, protocol: Protocol, window: &mut Window, cx: &mut Context<ServerFields>) {
        if self.protocol == protocol {
            return;
        }
        let usual = port(Some(self.protocol), self.incoming.security).to_string();
        self.protocol = protocol;
        self.incoming.host.update(cx, |field, cx| {
            let host = host(&field.value(), protocol);
            field.set_value(host, window, cx);
        });
        if self.incoming.port.read(cx).value() == usual {
            let new = port(Some(protocol), self.incoming.security).to_string();
            self.incoming.port.update(cx, |field, cx| field.set_value(new, window, cx));
        }
        cx.notify();
    }

    /// Another kind of connection has another port, unless the user chose one of their own.
    fn set_security(&mut self, outgoing: bool, security: Security, window: &mut Window, cx: &mut Context<ServerFields>) {
        let protocol = (!outgoing).then_some(self.protocol);
        let fields = if outgoing { &mut self.outgoing } else { &mut self.incoming };
        let usual = port(protocol, fields.security).to_string();
        fields.security = security;
        let typed = fields.port.read(cx).value();
        if typed.is_empty() || typed == usual {
            let new = port(protocol, security).to_string();
            fields.port.update(cx, |field, cx| field.set_value(new, window, cx));
        }
        cx.notify();
    }

    fn render_server(&self, outgoing: bool, title: SharedString, more: Option<AnyElement>, cx: &mut Context<ServerFields>) -> Div {
        let fields = if outgoing { &self.outgoing } else { &self.incoming };
        let id = if outgoing { "outgoing" } else { "incoming" };
        let own = cx.weak_entity();
        let picks = vec![Pick::new(Security::Tls, "TLS"), Pick::new(Security::StartTls, "STARTTLS"), Pick::new(Security::Plain, tr!("account.no_encryption"))];
        let security = choice((id, 0usize), tr!("account.security"), &fields.security, picks, move |security, window, cx| {
            let _ = own.update(cx, |this, cx| this.set_security(outgoing, security, window, cx));
        });
        let input = |state: &Entity<InputState>, name: SharedString| ui::input(state).h(CONTROL).aria_label(name);
        v_flex()
            .gap_2p5()
            .child(h_flex().gap_2().child(div().flex_1().font_semibold().child(title)).children(more.map(|more| div().w(RIGHT).flex_none().child(more))))
            .child(
                h_flex()
                    .gap_2()
                    .items_end()
                    .child(field(tr!("account.host"), input(&fields.host, tr!("account.host"))).flex_1().min_w_0())
                    .child(field(tr!("account.port"), input(&fields.port, tr!("account.port"))).w(RIGHT).flex_none()),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_end()
                    .child(field(tr!("account.user"), input(&fields.user, tr!("account.user"))).flex_1().min_w_0())
                    .child(field(tr!("account.security"), v_flex().h(CONTROL).justify_center().child(security)).w(RIGHT).flex_none()),
            )
    }
}

impl Render for ServerFields {
    fn render(&mut self, _: &mut Window, cx: &mut Context<ServerFields>) -> impl IntoElement {
        let own = cx.weak_entity();
        let kind = (!self.settled).then(|| {
            choice("protocol", tr!("account.protocol"), &self.protocol, vec![Pick::new(Protocol::Imap, "IMAP"), Pick::new(Protocol::Pop, "POP")], move |protocol, window, cx| {
                let _ = own.update(cx, |this, cx| this.set_protocol(protocol, window, cx));
            })
        });
        let pop = (self.protocol == Protocol::Pop).then(|| div().text_xs().text_color(cx.theme().muted_foreground).child(tr!("account.pop_note")));
        v_flex().gap_5().text_size(TEXT).child(self.render_server(false, tr!("account.incoming"), kind, cx).children(pop)).child(self.render_server(true, tr!("account.outgoing"), None, cx))
    }
}

#[cfg(test)]
mod tests {
    use betterletter_core::{Protocol, Security};

    use super::{host, port};

    #[test]
    fn another_kind_of_server_has_another_name_and_port() {
        assert_eq!((host("imap.example.com", Protocol::Pop), host("pop.example.com", Protocol::Imap)), ("pop.example.com".into(), "imap.example.com".into()));
        assert_eq!(host("mail.example.com", Protocol::Pop), "mail.example.com");
        assert_eq!((port(Some(Protocol::Imap), Security::Tls), port(Some(Protocol::Pop), Security::StartTls), port(None, Security::StartTls)), (993, 110, 587));
    }
}
