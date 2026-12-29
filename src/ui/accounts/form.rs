//! An account from its address alone: the servers are looked up, the user signs in the way the provider wants it, and
//! nothing is kept before it worked. The same form puts an account right that is here already.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use betterletter_core::discovery::{self, Found, Source};
use betterletter_core::engine::{Kept, Side, Status, check};
use betterletter_core::oauth::{self, Page, Pending, Tokens};
use betterletter_core::{Account, Error, Protocol, Provider, Security, Server, SignIn, address};
use gpui_kit::base::{ElementExt as _, TestSupportExt as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::servers::{Entered, ServerFields};
use super::{field, help, note, steps};
use crate::errors::{distrust, explain, in_short};
use crate::post::Post;
use crate::settings::{self, Settings};
use crate::tr;
use crate::ui::{self, Alert, CONTROL, TEXT, Tone, Variant, motion};

/// The account is here, or works again.
pub struct Done;

enum Step {
    Address,
    SignIn,
    Browser(Waiting),
    /// The browser signed in as someone else than the address says.
    Someone(Tokens),
}

/// A sign-in that goes on in the browser, given up when nobody waits for it any more.
struct Waiting {
    url: String,
    stop: Arc<AtomicBool>,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

enum Failure {
    /// What is missing in the form.
    Form(SharedString),
    /// What a server said, and which.
    Server(Option<Side>, Error),
}

pub struct AccountForm {
    post: Entity<Post>,
    /// The account to put right; None for a new one.
    of: Option<Account>,
    step: Step,
    email: Entity<InputState>,
    name: Entity<InputState>,
    password: Entity<InputState>,
    /// For a domain of one's own at iCloud: the address that signs in there.
    icloud: Entity<InputState>,
    servers: Entity<ServerFields>,
    servers_open: bool,
    /// What to know of the servers before they are used: nobody confirmed them, or none were found.
    caution: Option<SharedString>,
    /// Where mail comes in, for the help with the password. Not as it is typed: the steps would come and go under the
    /// pointer.
    at: (String, u16),
    provider: Provider,
    /// The provider's own name; empty for a domain nobody knows.
    provider_name: String,
    ways: Vec<SignIn>,
    way: SignIn,
    /// What the user registered with the provider, for the sign-in in the browser.
    program: Entity<InputState>,
    secret: Entity<InputState>,
    /// Certificates the user trusts though the system does not.
    accepted: Vec<String>,
    /// What the app is at right now.
    doing: Option<SharedString>,
    failure: Option<Failure>,
    /// It has not been brought into view yet: the button that was pressed may stand far below it.
    unseen: bool,
    /// What the form is scrolled with, and the way it is on: from where, to where and since when.
    scroll: ScrollHandle,
    glide: Option<(Pixels, Pixels, Instant)>,
    /// What was signed in with last: trusting a certificate goes on with it.
    kept: Option<Kept>,
    work: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Done> for AccountForm {}

impl Focusable for AccountForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.step {
            Step::Address => self.email.focus_handle(cx),
            _ => self.password.focus_handle(cx),
        }
    }
}

/// The user's full name, as the system knows it.
fn own_name() -> String {
    #[cfg(target_os = "macos")]
    let name = objc2_foundation::NSFullUserName().to_string();
    #[cfg(target_os = "linux")]
    let name = Some(gtk::glib::real_name().to_string_lossy().into_owned()).filter(|name| name != "Unknown").unwrap_or_default();
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let name = String::new();
    name.trim().to_string()
}

impl AccountForm {
    pub fn new(of: Option<Account>, window: &mut Window, cx: &mut Context<AccountForm>) -> AccountForm {
        let post = Post::of(cx);
        let mut subscriptions = Vec::new();
        let mut input = |hint: SharedString, value: String, masked: bool, cx: &mut Context<AccountForm>| {
            let state = cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(value).masked(masked));
            subscriptions.push(cx.subscribe_in(&state, window, |this: &mut AccountForm, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.go_on(window, cx),
                InputEvent::Change => {
                    // What was wrong is being put right.
                    if let Some(Failure::Form(_)) = this.failure {
                        this.failure = None;
                    }
                    cx.notify();
                }
                _ => {}
            }));
            state
        };
        let own = of.clone().unwrap_or_default();
        let name = match &of {
            Some(account) => account.name.clone(),
            None => post.read(cx).accounts.first().map(|account| account.name.clone()).filter(|name| !name.is_empty()).unwrap_or_else(own_name),
        };
        let email = input(tr!("account.email_hint"), own.email.clone(), false, cx);
        let name = input(tr!("account.name_hint"), name, false, cx);
        let password = input(if of.is_some() { tr!("account.password_kept") } else { "".into() }, String::new(), true, cx);
        let icloud = input(tr!("account.icloud_hint"), String::new(), false, cx);
        let program = input("".into(), String::new(), false, cx);
        let secret = input("".into(), String::new(), true, cx);
        let servers = cx.new(|cx| ServerFields::new(of.is_some(), window, cx));
        subscriptions.push(cx.subscribe_in(&servers, window, |this, _, _: &Entered, window, cx| this.go_on(window, cx)));
        // The app may get its client ID in the settings meanwhile.
        subscriptions.push(cx.observe_global::<Settings>(|_, cx| cx.notify()));
        let failure = of.as_ref().and_then(|account| match post.read(cx).status(account.id) {
            Status::Blocked(error) => Some(Failure::Server(None, error)),
            Status::Offline(said) => Some(Failure::Server(None, Error::Offline(said))),
            _ => None,
        });
        if let Some(account) = &of {
            servers.update(cx, |servers, cx| servers.set(account.protocol, &account.imap, &account.smtp, window, cx));
        }
        AccountForm {
            post,
            step: if of.is_some() { Step::SignIn } else { Step::Address },
            email,
            name,
            password,
            icloud,
            servers,
            servers_open: false,
            caution: None,
            at: (own.imap.host.clone(), own.imap.port),
            provider: own.provider,
            provider_name: String::new(),
            ways: match own.provider {
                Provider::Google => vec![SignIn::OAuth, SignIn::Password],
                Provider::Microsoft => vec![SignIn::OAuth],
                _ => vec![SignIn::Password],
            },
            way: own.sign_in,
            program,
            secret,
            accepted: own.accepted,
            doing: None,
            failure,
            unseen: false,
            scroll: ScrollHandle::new(),
            glide: None,
            kept: None,
            work: Task::ready(()),
            _subscriptions: subscriptions,
            of,
        }
    }

    /// For what the form stands in and scrolls with it.
    pub fn scroll(&self) -> &ScrollHandle {
        &self.scroll
    }

    /// Sets out to the reason something failed, once it is known where it stands.
    fn reveal(&mut self, reason: Bounds<Pixels>, cx: &mut Context<AccountForm>) {
        let over = self.scroll.bounds().top() + px(8.) - reason.top();
        if std::mem::take(&mut self.unseen) && over > px(0.) {
            let from = self.scroll.offset().y;
            self.glide = Some((from, (from + over).min(px(0.)), cx.background_executor().now()));
            cx.notify();
        }
    }

    fn typed(&self, field: &Entity<InputState>, cx: &App) -> String {
        field.read(cx).value().trim().to_string()
    }

    fn domain(&self, cx: &App) -> String {
        address::split(&self.typed(&self.email, cx)).map(|(_, domain)| domain.to_ascii_lowercase()).unwrap_or_default()
    }

    /// The registered program to sign in with, once there is one.
    fn program(&self, cx: &App) -> Option<oauth::App> {
        cx.global::<Settings>().apps().of(self.provider).cloned()
    }

    /// iCloud serves the address, but the one that signs in there is another.
    fn asks_icloud(&self, cx: &App) -> bool {
        self.of.is_none() && self.provider == Provider::ICloud && Provider::of_domain(&self.domain(cx)) != Some(Provider::ICloud)
    }

    fn fail(&mut self, failure: Failure, cx: &mut Context<AccountForm>) {
        self.doing = None;
        (self.failure, self.unseen) = (Some(failure), true);
        cx.notify();
    }

    /// Enter, or the button at the end of the form.
    fn go_on(&mut self, window: &mut Window, cx: &mut Context<AccountForm>) {
        if self.doing.is_some() {
            return;
        }
        match self.step {
            Step::Address => self.look(window, cx),
            Step::SignIn => self.sign_in(window, cx),
            Step::Browser(_) | Step::Someone(_) => {}
        }
    }

    // The address.

    fn look(&mut self, window: &mut Window, cx: &mut Context<AccountForm>) {
        let email = self.typed(&self.email, cx);
        if !address::valid(&email) {
            self.email.update(cx, |field, cx| field.focus(window, cx));
            return self.fail(Failure::Form(tr!("account.not_an_address")), cx);
        }
        if self.post.read(cx).known.iter().any(|account| account.email.eq_ignore_ascii_case(&email)) {
            return self.fail(Failure::Form(tr!("account.already_here")), cx);
        }
        self.failure = None;
        self.doing = Some(tr!("account.looking"));
        cx.notify();
        let asked = email.clone();
        let found = cx.background_spawn(async move { discovery::discover(&asked) });
        self.work = cx.spawn_in(window, async move |this, cx| {
            let found = found.await;
            let _ = this.update_in(cx, |this, window, cx| this.found(&email, found.ok(), window, cx));
        });
    }

    /// Goes on to the sign-in with the servers of the address, or with fields for them when none answered.
    fn found(&mut self, email: &str, found: Option<Found>, window: &mut Window, cx: &mut Context<AccountForm>) {
        self.doing = None;
        self.caution = match &found {
            Some(Found { source: Source::Guess, .. }) => Some(tr!("account.guessed")),
            Some(_) => None,
            None => Some(tr!("account.not_found", domain = self.domain(cx))),
        };
        self.servers_open = self.caution.is_some();
        self.accepted.clear();
        match found {
            Some(Found { servers, .. }) => {
                self.provider = servers.provider;
                self.provider_name = servers.name;
                self.ways = servers.sign_in;
                self.at = (servers.imap.host.clone(), servers.imap.port);
                self.servers.update(cx, |fields, cx| fields.set(Protocol::Imap, &servers.imap, &servers.smtp, window, cx));
            }
            None => {
                let domain = self.domain(cx);
                self.provider = Provider::Other;
                self.provider_name = String::new();
                self.ways = vec![SignIn::Password];
                self.at = Default::default();
                let server = |name: &str, port| Server::new(format!("{name}.{domain}"), port, Security::Tls, email);
                self.servers.update(cx, |fields, cx| fields.set(Protocol::Imap, &server("imap", 993), &server("smtp", 465), window, cx));
            }
        }
        // The browser first where this app may use it; a password is there without any preparation.
        self.way = match self.ways.as_slice() {
            [SignIn::OAuth, SignIn::Password] if self.program(cx).is_none() => SignIn::Password,
            ways => ways.first().copied().unwrap_or_default(),
        };
        self.step = Step::SignIn;
        let first = if self.asks_icloud(cx) { &self.icloud } else { &self.password };
        first.update(cx, |field, cx| field.focus(window, cx));
        cx.notify();
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<AccountForm>) {
        self.work = Task::ready(());
        self.doing = None;
        self.failure = None;
        self.step = Step::Address;
        self.password.update(cx, |field, cx| field.set_value("", window, cx));
        self.email.update(cx, |field, cx| field.focus(window, cx));
        cx.notify();
    }

    // Signing in.

    fn sign_in(&mut self, window: &mut Window, cx: &mut Context<AccountForm>) {
        if self.way == SignIn::OAuth {
            return self.open_browser(window, cx);
        }
        if self.asks_icloud(cx) {
            let own = self.typed(&self.icloud, cx);
            if own.is_empty() {
                self.icloud.update(cx, |field, cx| field.focus(window, cx));
                return self.fail(Failure::Form(tr!("account.icloud_missing")), cx);
            }
            self.servers.update(cx, |servers, cx| servers.set_user(&own, window, cx));
        }
        let password = help::tidy(self.provider, &self.password.read(cx).value());
        let kept = match &self.of {
            // The one in the keychain, which the user need not know any more.
            Some(account) if password.is_empty() && account.sign_in == SignIn::Password => None,
            _ if password.is_empty() => {
                self.password.update(cx, |field, cx| field.focus(window, cx));
                return self.fail(Failure::Form(tr!("account.password_missing")), cx);
            }
            _ => Some(Kept::Password(password)),
        };
        self.check(kept, window, cx);
    }

    fn open_browser(&mut self, window: &mut Window, cx: &mut Context<AccountForm>) {
        let typed = oauth::App { id: self.typed(&self.program, cx), secret: self.typed(&self.secret, cx) };
        if !typed.id.is_empty() {
            let provider = self.provider;
            settings::change(cx, |settings| match provider {
                Provider::Google => settings.google = typed,
                _ => settings.microsoft = typed,
            });
        }
        let Some(program) = self.program(cx) else {
            self.program.update(cx, |field, cx| field.focus(window, cx));
            return self.fail(Failure::Form(tr!("account.program_missing")), cx);
        };
        let pending = match Pending::start(self.provider, &program, &self.typed(&self.email, cx)) {
            Ok(pending) => pending,
            Err(error) => return self.fail(Failure::Server(None, error), cx),
        };
        crate::files::browse(&pending.url, cx);
        self.failure = None;
        self.step = Step::Browser(Waiting { url: pending.url.clone(), stop: pending.canceller() });
        cx.notify();
        let page = Page { done: tr!("account.browser_done").to_string(), failed: tr!("account.browser_failed").to_string() };
        // A thread of its own: it may stand still for minutes.
        let (sender, answer) = async_channel::bounded(1);
        std::thread::spawn(move || drop(sender.send_blocking(pending.wait(&page))));
        self.work = cx.spawn_in(window, async move |this, cx| {
            let Ok(answer) = answer.recv().await else { return };
            let _ = this.update_in(cx, |this, window, cx| this.came_back(answer, window, cx));
        });
    }

    fn came_back(&mut self, answer: Result<Tokens, Error>, window: &mut Window, cx: &mut Context<AccountForm>) {
        cx.activate(true);
        window.activate_window();
        let tokens = match answer {
            Ok(tokens) => tokens,
            Err(error) => {
                self.step = Step::SignIn;
                return self.fail(Failure::Server(None, error), cx);
            }
        };
        let typed = self.typed(&self.email, cx);
        match &tokens.email {
            Some(signed) if !signed.eq_ignore_ascii_case(&typed) => {
                self.step = Step::Someone(tokens);
                cx.notify();
            }
            _ => self.keep_tokens(tokens, false, window, cx),
        }
    }

    /// Goes on with who signed in. `instead`: their address takes the place of the one that was typed.
    fn keep_tokens(&mut self, tokens: Tokens, instead: bool, window: &mut Window, cx: &mut Context<AccountForm>) {
        self.step = Step::SignIn;
        let signed = tokens.email.clone().unwrap_or_else(|| self.typed(&self.email, cx));
        if instead {
            self.email.update(cx, |field, cx| field.set_value(signed.clone(), window, cx));
        }
        self.servers.update(cx, |servers, cx| servers.set_user(&signed, window, cx));
        self.check(Some(Kept::Tokens(tokens)), window, cx);
    }

    /// The account as the form has it; None while a server is missing.
    fn account(&self, cx: &App) -> Option<Account> {
        let (protocol, imap, smtp) = self.servers.read(cx).read(cx)?;
        let own = self.of.clone().unwrap_or_else(|| Account { label: self.label(cx), ..Account::default() });
        let user = |server: Server, email: &str| if server.user.is_empty() { Server { user: email.to_string(), ..server } } else { server };
        let email = if self.of.is_some() { own.email.clone() } else { self.typed(&self.email, cx) };
        Some(Account {
            name: self.typed(&self.name, cx),
            provider: self.provider,
            protocol,
            imap: user(imap, &email),
            smtp: user(smtp, &email),
            sign_in: self.way,
            accepted: self.accepted.clone(),
            email,
            ..own
        })
    }

    /// What the sidebar calls a new account: its provider, unless another account is called that already.
    fn label(&self, cx: &App) -> String {
        let personal = Provider::of_domain(&self.domain(cx)).is_some();
        let label = match self.provider {
            Provider::ICloud if personal => "iCloud",
            Provider::Google if personal => "Gmail",
            Provider::Microsoft if personal => "Outlook",
            _ => "",
        };
        let taken = self.post.read(cx).known.iter().any(|account| account.label == label);
        if taken { String::new() } else { label.to_string() }
    }

    /// Signs in at both servers, and only then keeps the account. Without `kept` it is what the keychain has.
    fn check(&mut self, kept: Option<Kept>, window: &mut Window, cx: &mut Context<AccountForm>) {
        let Some(account) = self.account(cx) else {
            self.servers_open = true;
            return self.fail(Failure::Form(tr!("account.server_missing")), cx);
        };
        self.failure = None;
        self.at = (account.imap.host.clone(), account.imap.port);
        self.kept = kept.clone();
        self.doing = Some(tr!("account.signing_in"));
        cx.notify();
        let engine = self.post.read(cx).engine.clone();
        let new = self.of.is_none();
        let work = cx.background_spawn(async move {
            let account = match &kept {
                Some(kept) => check(&account, kept).map_err(|(side, error)| (Some(side), error))?,
                None => {
                    for side in [Side::Incoming, Side::Outgoing] {
                        engine.try_server(&account, side).map_err(|error| (Some(side), error))?;
                    }
                    account
                }
            };
            let saved = match (&kept, new) {
                (Some(kept), true) => engine.add_account(&account, kept).map(|_| ()),
                (kept, _) => engine.update_account(&account, kept.as_ref()),
            };
            saved.map_err(|error| (None, error))
        });
        self.work = cx.spawn_in(window, async move |this, cx| {
            let done = work.await;
            let _ = this.update_in(cx, |this, window, cx| match done {
                Ok(()) => {
                    this.kept = None;
                    this.post.update(cx, |post, cx| {
                        post.reload(cx);
                        cx.notify();
                    });
                    cx.emit(Done);
                }
                Err((side, error)) => {
                    // Not found or not answering: the names of the servers are the first to look at.
                    self::open_servers(this, &error);
                    if matches!(error, Error::SignIn(_)) && this.way == SignIn::Password {
                        this.password.update(cx, |field, cx| field.focus(window, cx));
                    }
                    this.fail(Failure::Server(side, error), cx);
                }
            });
        });
    }

    fn trust(&mut self, fingerprint: String, window: &mut Window, cx: &mut Context<AccountForm>) {
        self.accepted.push(fingerprint);
        let kept = self.kept.clone();
        self.check(kept, window, cx);
    }

    // What it looks like.

    fn render_failure(&self, cx: &mut Context<AccountForm>) -> Option<AnyElement> {
        let form = cx.weak_entity();
        let reveal = move |bounds, _: &mut Window, cx: &mut App| drop(form.update(cx, |form, cx| form.reveal(bounds, cx)));
        self.render_reason(cx).map(|reason| div().child(reason).on_prepaint(reveal).into_any_element())
    }

    fn render_reason(&self, cx: &mut Context<AccountForm>) -> Option<AnyElement> {
        match self.failure.as_ref()? {
            Failure::Form(text) => Some(div().id("missing").test_support().role(gpui_kit::Role::Alert).text_size(TEXT).text_color(cx.theme().danger).child(text.clone()).into_any_element()),
            Failure::Server(_, Error::Certificate(certificate)) => {
                let fingerprint = certificate.fingerprint.clone();
                Some(
                    Alert::new("failure", Tone::Warning, tr!("account.certificate_text", reason = distrust(&certificate.reason)))
                        .title(tr!("account.certificate_title", host = certificate.host))
                        .child(note(tr!("account.fingerprint", fingerprint = certificate.fingerprint), cx))
                        .child(
                            h_flex()
                                .pt_1()
                                .child(ui::button("trust", Variant::Secondary, tr!("account.trust")).on_click(cx.listener(move |this, _, window, cx| this.trust(fingerprint.clone(), window, cx)))),
                        )
                        .into_any_element(),
                )
            }
            Failure::Server(side, error) => {
                // While the servers are being typed the reason alone helps, and nothing tries again by itself here.
                let text = if matches!(error, Error::Offline(_)) { in_short(error) } else { explain(error) };
                let more = matches!(error, Error::SignIn(_)) && self.way == SignIn::Password && self.provider == Provider::Other;
                let more = more.then(|| note(tr!("account.password_tip"), cx));
                let alert = Alert::new("failure", Tone::Danger, text);
                let alert = match side {
                    Some(Side::Incoming) => alert.title(tr!("account.incoming_failed")),
                    Some(Side::Outgoing) => alert.title(tr!("account.outgoing_failed")),
                    None => alert,
                };
                Some(alert.children(more).into_any_element())
            }
        }
    }

    fn render_address(&self, cx: &mut Context<AccountForm>) -> Div {
        let busy = self.doing.is_some();
        v_flex()
            .gap_4()
            .child(field(tr!("account.email"), ui::input(&self.email).h(CONTROL).disabled(busy).aria_label(tr!("account.email"))))
            .child(field(tr!("account.name"), ui::input(&self.name).h(CONTROL).disabled(busy).aria_label(tr!("account.name"))))
            .children(self.render_failure(cx))
            .child(self.render_go_on(tr!("account.continue"), cx))
    }

    /// The main button, which says what goes on while the app is at it.
    fn render_go_on(&self, name: SharedString, cx: &mut Context<AccountForm>) -> Div {
        let doing = self.doing.clone();
        let busy = doing.is_some();
        let button = ui::button("go-on", Variant::Primary, doing.unwrap_or(name)).loading(busy).disabled(busy).on_click(cx.listener(|this, _, window, cx| this.go_on(window, cx)));
        let cancel = busy.then(|| {
            ui::button("stop", Variant::Ghost, tr!("dialog.cancel")).on_click(cx.listener(|this, _, _, cx| {
                this.work = Task::ready(());
                this.doing = None;
                cx.notify();
            }))
        });
        h_flex().pt_1().gap_2().justify_end().children(cancel).child(button)
    }

    /// Who signs in, and at whose servers.
    fn render_who(&self, cx: &mut Context<AccountForm>) -> Div {
        let email: SharedString = self.typed(&self.email, cx).into();
        let name: SharedString = match self.provider {
            Provider::ICloud => "iCloud".into(),
            Provider::Google => "Google".into(),
            Provider::Microsoft => "Microsoft".into(),
            _ if self.provider_name.is_empty() => self.domain(cx).into(),
            _ => self.provider_name.clone().into(),
        };
        let theme = cx.theme();
        let tile = div()
            .flex_none()
            .size_10()
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .child(Icon::new(ui::icons::AppIcon::Mail).size_5());
        let other = self.of.is_none().then(|| ui::button("other-address", Variant::Ghost, tr!("account.other_address")).h(px(28.)).on_click(cx.listener(|this, _, window, cx| this.back(window, cx))));
        h_flex()
            .gap_3()
            .child(tile)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().font_family(ui::DISPLAY_FONT).text_base().font_medium().child(name))
                    .child(div().truncate().text_xs().text_color(theme.muted_foreground).child(email)),
            )
            .children(other)
    }

    fn render_link(&self, id: &'static str, link: &'static str) -> impl IntoElement + use<> {
        ui::button(id, Variant::Secondary, tr!("account.open", place = help::place(link))).h(px(28.)).icon(IconName::ExternalLink).on_click(move |_, _, cx| crate::files::browse(link, cx))
    }

    fn render_password(&self, cx: &mut Context<AccountForm>) -> Div {
        let busy = self.doing.is_some();
        let help = help::password(self.provider, &self.at.0, self.at.1);
        let name = help.as_ref().map_or_else(|| tr!("account.password"), |help| help.password.clone());
        let icloud = self
            .asks_icloud(cx)
            .then(|| field(tr!("account.icloud_user"), ui::input(&self.icloud).h(CONTROL).disabled(busy).aria_label(tr!("account.icloud_user"))).child(note(tr!("account.icloud_note"), cx)));
        v_flex()
            .gap_4()
            .when_some(help, |this, help| this.child(steps("help", help.steps, cx).child(h_flex().pl(px(26.)).child(self.render_link("open-help", help.link)))))
            .children(icloud)
            .child(field(name.clone(), ui::input(&self.password).h(CONTROL).mask_toggle().disabled(busy).aria_label(name)))
    }

    /// What it takes until the browser can be used: the app has to be known to the provider.
    fn render_program(&self, cx: &mut Context<AccountForm>) -> Option<Div> {
        if self.program(cx).is_some() {
            return None;
        }
        let program = help::program(self.provider)?;
        Some(
            v_flex()
                .gap_4()
                .child(div().text_size(TEXT).text_color(cx.theme().secondary_foreground).child(program.why))
                .child(steps("program-steps", program.steps, cx).child(h_flex().pl(px(26.)).child(self.render_link("open-program", program.link))))
                .child(field(tr!("account.program_id"), ui::input(&self.program).h(CONTROL).aria_label(tr!("account.program_id"))))
                .when(program.secret, |this| this.child(field(tr!("account.program_secret"), ui::input(&self.secret).h(CONTROL).mask_toggle().aria_label(tr!("account.program_secret"))))),
        )
    }

    fn render_servers(&self, cx: &mut Context<AccountForm>) -> Div {
        let open = self.servers_open;
        let head = h_flex()
            .id("servers")
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(tr!("account.servers"))
            .aria_expanded(open)
            // The arrow has room around it: this puts it under the edge of the fields.
            .ml(px(-4.))
            .gap_1()
            .text_size(TEXT)
            .font_medium()
            .text_color(cx.theme().secondary_foreground)
            .cursor_pointer()
            .child(ui::chevron("servers-chevron", open).small())
            .child(tr!("account.servers"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.servers_open = !this.servers_open;
                cx.notify();
            }));
        let caution = self.caution.clone().map(|text| Alert::new("caution", Tone::Warning, text));
        v_flex().gap_3().child(h_flex().child(head)).when(open, |this| this.children(caution).child(self.servers.clone()))
    }

    fn render_sign_in(&self, cx: &mut Context<AccountForm>) -> Div {
        let oauth = self.way == SignIn::OAuth;
        let other = self.ways.iter().copied().find(|way| *way != self.way).filter(|_| self.doing.is_none());
        let name = match (oauth, self.of.is_some()) {
            (true, _) => tr!("account.sign_in_with", name = if self.provider == Provider::Google { "Google" } else { "Microsoft" }),
            (false, true) => tr!("dialog.save"),
            (false, false) => tr!("account.add"),
        };
        let switch = other.map(|way| {
            let label = if way == SignIn::OAuth { tr!("account.use_browser") } else { tr!("account.use_password") };
            h_flex().ml(px(-4.)).child(ui::button("other-way", Variant::Ghost, label).h(px(28.)).px_1().text_color(cx.theme().link).on_click(cx.listener(move |this, _, _, cx| {
                this.way = way;
                this.failure = None;
                cx.notify();
            })))
        });
        let named = self.of.is_some().then(|| field(tr!("account.name"), ui::input(&self.name).h(CONTROL).aria_label(tr!("account.name"))));
        v_flex()
            .gap_4()
            .child(self.render_who(cx))
            .children(self.render_failure(cx))
            .children(named)
            .map(|this| if oauth { this.children(self.render_program(cx)) } else { this.child(self.render_password(cx)) })
            .children(switch)
            .child(self.render_servers(cx))
            .child(self.render_go_on(name, cx))
    }

    fn render_browser(&self, url: &str, cx: &mut Context<AccountForm>) -> Div {
        let url = url.to_string();
        v_flex()
            .gap_4()
            .child(self.render_who(cx))
            .child(Alert::new("browser", Tone::Info, tr!("account.browser_text")).title(tr!("account.browser_title")).icon(gpui_kit::component::spinner::Spinner::new()))
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(ui::button("stop-browser", Variant::Ghost, tr!("dialog.cancel")).on_click(cx.listener(|this, _, _, cx| {
                        this.work = Task::ready(());
                        this.step = Step::SignIn;
                        cx.notify();
                    })))
                    .child(ui::button("browser-again", Variant::Secondary, tr!("account.browser_again")).on_click(move |_, _, cx| crate::files::browse(&url, cx))),
            )
    }

    fn render_someone(&self, tokens: &Tokens, cx: &mut Context<AccountForm>) -> Div {
        let (typed, signed) = (self.typed(&self.email, cx), tokens.email.clone().unwrap_or_default());
        // An account that is here keeps its address.
        let new = self.of.is_none().then(|| {
            let tokens = tokens.clone();
            ui::button("take-signed", Variant::Primary, tr!("account.take", email = signed)).on_click(cx.listener(move |this, _, window, cx| this.keep_tokens(tokens.clone(), true, window, cx)))
        });
        let same = tokens.clone();
        v_flex().gap_4().child(self.render_who(cx)).child(Alert::new("someone", Tone::Warning, tr!("account.someone_text", typed = typed)).title(tr!("account.someone_title", signed = signed))).child(
            v_flex()
                .gap_2()
                .children(new)
                .child(
                    ui::button("keep-typed", Variant::Secondary, tr!("account.keep", email = typed))
                        .on_click(cx.listener(move |this, _, window, cx| this.keep_tokens(same.clone(), false, window, cx))),
                )
                .child(ui::button("browser-other", Variant::Ghost, tr!("account.browser_other")).on_click(cx.listener(|this, _, window, cx| this.open_browser(window, cx)))),
        )
    }
}

fn open_servers(form: &mut AccountForm, error: &Error) {
    if matches!(error, Error::Offline(_) | Error::Protocol(_)) && form.provider == Provider::Other {
        form.servers_open = true;
    }
}

impl Render for AccountForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<AccountForm>) -> impl IntoElement {
        if let Some((from, to, since)) = self.glide {
            let part = motion::come(since, cx.theme().motion_tokens().duration_normal, window, cx);
            self.scroll.set_offset(point(self.scroll.offset().x, from + (to - from) * part));
            self.glide = self.glide.filter(|_| part < 1.);
        }
        let body = match &self.step {
            Step::Address => self.render_address(cx),
            Step::SignIn => self.render_sign_in(cx),
            Step::Browser(waiting) => self.render_browser(&waiting.url, cx),
            Step::Someone(tokens) => self.render_someone(tokens, cx),
        };
        v_flex().id("account-form").test_support().w_full().gap_4().text_size(TEXT).child(body)
    }
}
