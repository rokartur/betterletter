//! Notifications over the D-Bus of the desktop. GPUI has them too, but without a picture, without a way to take one back,
//! and with a thread and a connection for each that is on the screen.

use std::collections::{HashMap, VecDeque};

use async_channel::{Receiver, Sender};
use futures_lite::{StreamExt as _, stream};
use gpui_kit::component::{ActiveTheme as _, oklch};
use gpui_kit::{App, AppContext as _, Global, Rgba};
use gtk::cairo;
use zbus::zvariant::{Structure, Value};
use zbus::{Connection, Proxy};

use super::{Note, shorten};
use crate::{APP_ID, tr};

/// The name of the action that is a click on the notification itself.
const CLICK: &str = "default";
/// The sides of the picture, in pixels.
const FACE: i32 = 128;
/// How many can still be answered or taken back; the oldest is let go for one more.
const MOST: usize = 32;
/// A longer text only fills the screen.
const LONGEST: usize = 180;
/// `NotificationClosed` for one whose time was up: it may live on in the list of the desktop, where its buttons still work.
const EXPIRED: u32 = 1;

struct Bubbles {
    orders: Sender<Order>,
    /// The tags of those that may still be there and go once their mail is seen.
    shown: VecDeque<String>,
}

impl Global for Bubbles {}

enum Order {
    Show(Box<Bubble>),
    TakeBack(String),
}

struct Bubble {
    note: Note,
    app: String,
    open: String,
    face: Option<Face>,
}

struct Face {
    width: i32,
    height: i32,
    bytes: Vec<u8>,
}

enum News {
    Answered(String, Option<String>),
    Gone(String),
}

enum Heard {
    Order(Order),
    Pressed(u32, String),
    Closed(u32, u32),
}

/// Calls `answered` with the tag of a notification and the button, or none for a click on the notification itself.
pub fn listen(answered: fn(&str, Option<&str>, &mut App), cx: &mut App) {
    let (orders, taken) = async_channel::bounded(MOST);
    let (tell, news) = async_channel::unbounded();
    cx.set_global(Bubbles { orders, shown: VecDeque::new() });
    cx.background_spawn(async move {
        if let Err(error) = serve(taken, tell).await {
            eprintln!("betterletter: no notifications: {error}");
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        while let Ok(news) = news.recv().await {
            cx.update(|cx| match news {
                News::Answered(tag, action) => {
                    forget(&tag, cx);
                    answered(&tag, action.as_deref(), cx);
                }
                News::Gone(tag) => forget(&tag, cx),
            });
        }
    })
    .detach();
}

fn forget(tag: &str, cx: &mut App) {
    cx.global_mut::<Bubbles>().shown.retain(|own| own != tag);
}

pub fn post(note: Note, cx: &mut App) {
    if !cx.has_global::<Bubbles>() {
        return;
    }
    let face = note.from.as_deref().and_then(|name| face(name, cx));
    let (tag, fades) = (note.tag.clone(), note.fades);
    let order = Order::Show(Box::new(Bubble { note, app: "BetterLetter".into(), open: tr!("news.open").to_string(), face }));
    let bubbles = cx.global_mut::<Bubbles>();
    if bubbles.orders.try_send(order).is_ok() {
        bubbles.shown.retain(|own| *own != tag);
        if fades {
            bubbles.shown.push_back(tag);
        }
        if bubbles.shown.len() > MOST {
            bubbles.shown.pop_front();
        }
    }
}

pub fn shown(cx: &App) -> Vec<String> {
    cx.try_global::<Bubbles>().map(|bubbles| bubbles.shown.iter().cloned().collect()).unwrap_or_default()
}

pub fn take_back(tag: &str, cx: &mut App) {
    if cx.global::<Bubbles>().orders.try_send(Order::TakeBack(tag.into())).is_ok() {
        forget(tag, cx);
    }
}

async fn serve(orders: Receiver<Order>, tell: Sender<News>) -> zbus::Result<()> {
    let bus = Connection::session().await?;
    let desktop = Proxy::new(&bus, "org.freedesktop.Notifications", "/org/freedesktop/Notifications", "org.freedesktop.Notifications").await?;
    let pressed = desktop.receive_signal("ActionInvoked").await?.filter_map(|said| said.body().deserialize().ok()).map(|(id, key)| Heard::Pressed(id, key));
    let closed = desktop.receive_signal("NotificationClosed").await?.filter_map(|said| said.body().deserialize().ok()).map(|(id, why)| Heard::Closed(id, why));
    let mut heard = std::pin::pin!(stream::or(orders.map(Heard::Order), stream::or(pressed, closed)));
    let mut can: Option<Vec<String>> = None;
    let mut known: VecDeque<(u32, String)> = VecDeque::new();
    while let Some(heard) = heard.next().await {
        match heard {
            Heard::Order(Order::Show(bubble)) => {
                // Asked with the first one, which is what starts the notifications of some desktops.
                if can.is_none() {
                    can = desktop.call("GetCapabilities", &()).await.ok();
                }
                let can = |what: &str| can.iter().flatten().any(|own| own == what);
                let before = known.iter().position(|(_, tag)| *tag == bubble.note.tag).and_then(|at| known.remove(at)).map_or(0, |(id, _)| id);
                match show(&desktop, &bubble, before, can("body-markup"), can("actions")).await {
                    Ok(id) => {
                        known.push_back((id, bubble.note.tag));
                        if known.len() > MOST {
                            known.pop_front();
                        }
                    }
                    Err(error) => eprintln!("betterletter: a notification was not shown: {error}"),
                }
            }
            Heard::Order(Order::TakeBack(tag)) => {
                if let Some((id, _)) = known.iter().position(|(_, own)| *own == tag).and_then(|at| known.remove(at)) {
                    // It may be gone already, which some desktops call an error.
                    let _ = desktop.call::<_, _, ()>("CloseNotification", &(id,)).await;
                }
            }
            // The signals tell of the notifications of every app.
            Heard::Pressed(id, key) => {
                if let Some((_, tag)) = known.iter().find(|(own, _)| *own == id) {
                    let _ = tell.try_send(News::Answered(tag.clone(), Some(key).filter(|key| key != CLICK)));
                }
            }
            Heard::Closed(id, why) if why != EXPIRED => {
                if let Some((_, tag)) = known.iter().position(|(own, _)| *own == id).and_then(|at| known.remove(at)) {
                    let _ = tell.try_send(News::Gone(tag));
                }
            }
            Heard::Closed(..) => {}
        }
    }
    Ok(())
}

async fn show(desktop: &Proxy<'_>, bubble: &Bubble, before: u32, markup: bool, buttons: bool) -> zbus::Result<u32> {
    let Bubble { note, app, open, face } = bubble;
    let lead_plain = shorten(&note.lead, 120);
    let text = shorten(&note.text, LONGEST);
    // Where the desktop reads markup a mail could put a link of its own there, and `Q&A <draft>` would break.
    let (lead, text) = if markup { (format!("<b>{}</b>", betterletter_core::html::escape(&lead_plain)), betterletter_core::html::escape(&text)) } else { (lead_plain, text) };
    let body = [lead, text].into_iter().zip([&note.lead, &note.text]).filter(|(_, own)| !own.is_empty()).map(|(shown, _)| shown).collect::<Vec<_>>().join("\n");
    let mut actions = Vec::new();
    if buttons {
        actions.extend([CLICK, open.as_str()]);
        actions.extend(note.actions.iter().flat_map(|(id, label)| [*id, label.as_ref()]));
    }
    let mut hints: HashMap<&str, Value> = HashMap::from([
        ("desktop-entry", APP_ID.into()),
        ("category", "email.arrived".into()),
        ("urgency", 1u8.into()),
        // The app plays the sound the user picked.
        ("suppress-sound", true.into()),
    ]);
    if let Some(account) = &note.account {
        hints.insert("x-kde-origin-name", account.as_str().into());
    }
    if let Some(Face { width, height, bytes }) = face {
        hints.insert("image-data", Structure::from((*width, *height, *width * 4, true, 8i32, 4i32, bytes.clone())).into());
    }
    desktop.call("Notify", &(app, before, APP_ID, &note.title, body, actions, hints, -1i32)).await
}

/// The initials of a person in a circle, in the colors `Avatar` has for them.
fn face(name: &str, cx: &App) -> Option<Face> {
    let words: String = name.split_whitespace().filter_map(|word| word.chars().next()).take(2).collect();
    let short = if words.chars().count() == 1 { name.trim().chars().take(2).collect() } else { words }.to_uppercase();
    if !short.chars().any(char::is_alphanumeric) {
        return None;
    }
    let hue = (gpui_kit::hash(&gpui_kit::SharedString::from(short.clone())) % 12) as f32 * 30.;
    let (back, front) = if cx.theme().is_dark() { (oklch(0.30, 0.05, hue), oklch(0.82, 0.11, hue)) } else { (oklch(0.97, 0.032, hue), oklch(0.50, 0.145, hue)) };
    draw(&short, back.into(), front.into()).ok()
}

fn draw(short: &str, back: Rgba, front: Rgba) -> Result<Face, cairo::Error> {
    let mut sheet = cairo::ImageSurface::create(cairo::Format::ARgb32, FACE, FACE)?;
    let pen = cairo::Context::new(&sheet)?;
    let middle = f64::from(FACE) / 2.;
    pen.arc(middle, middle, middle, 0., std::f64::consts::TAU);
    pen.set_source_rgb(back.r.into(), back.g.into(), back.b.into());
    pen.fill()?;
    pen.select_font_face("sans-serif", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    pen.set_font_size(middle * 0.8);
    let size = pen.text_extents(short)?;
    pen.move_to(middle - size.width() / 2. - size.x_bearing(), middle - size.height() / 2. - size.y_bearing());
    pen.set_source_rgb(front.r.into(), front.g.into(), front.b.into());
    pen.show_text(short)?;
    drop(pen);
    let mut bytes = sheet.data().map_err(|_| cairo::Error::SurfaceFinished)?.to_vec();
    // Cairo has blue first and colors dimmed by their transparency; notifications want neither.
    for pixel in bytes.as_chunks_mut::<4>().0 {
        let [b, g, r, a] = *pixel;
        let full = |part: u8| (u32::from(part) * 255).checked_div(a.into()).unwrap_or_default().min(255) as u8;
        *pixel = [full(r), full(g), full(b), a];
    }
    Ok(Face { width: FACE, height: FACE, bytes })
}
