//! The address book of this computer: what people look like, groups to write to at once, and names to complete, all of it
//! only once the user wants it. And the way back: a person of a message as a card the address book takes in.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use betterletter_core::store::fold;
use betterletter_core::{Address, Error, address};
use gpui_kit::{App, AppContext as _, Context, Entity, Global, Image, ImageFormat, ImageSource, Task};

use crate::post::Post;
use crate::settings::{self, Settings};

#[cfg(any(test, feature = "demo"))]
use crate::demo::contacts as system;

#[cfg(all(target_os = "macos", not(any(test, feature = "demo"))))]
mod system;

/// Neither the demo nor macOS.
#[cfg(not(any(test, feature = "demo", target_os = "macos")))]
mod system {
    use super::{Access, Book};

    pub struct Listener;

    pub fn access() -> Access {
        Access::None
    }

    pub fn read() -> Book {
        Book::default()
    }

    pub fn listen(_: async_channel::Sender<()>) -> Option<Listener> {
        None
    }
}

/// Whether the app may look into the address book.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Access {
    /// Nobody can let it: there is none, or this copy of the app has no name the system could ask about.
    #[default]
    None,
    /// The user has not been asked yet.
    #[allow(dead_code, reason = "the sample book asks nobody")]
    Unasked,
    Open,
    Closed,
}

pub struct Person {
    pub name: String,
    pub emails: Vec<String>,
    pub picture: Option<Arc<Image>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub name: String,
    pub people: Vec<Address>,
}

#[derive(Default)]
pub struct Book {
    pub people: Vec<Person>,
    pub groups: Vec<Group>,
}

/// Several changes at once, as an address book that syncs makes them, are read together.
const PAUSE: Duration = Duration::from_millis(800);

pub struct Contacts {
    pub access: Access,
    /// How many people it has, once it was read.
    pub people: Option<usize>,
    pub groups: Vec<Group>,
    /// By the address in small letters.
    faces: HashMap<String, Arc<Image>>,
    _reading: Task<()>,
    _listening: Option<(system::Listener, Task<()>)>,
}

struct Handle(Entity<Contacts>);

impl Global for Handle {}

impl Contacts {
    pub fn install(cx: &mut App) {
        let contacts = cx.new(|_| Contacts { access: system::access(), people: None, groups: Vec::new(), faces: HashMap::new(), _reading: Task::ready(()), _listening: None });
        cx.set_global(Handle(contacts.clone()));
        if cx.global::<Settings>().contacts == Some(true) {
            contacts.update(cx, |contacts, cx| contacts.read(cx));
        }
    }

    pub fn of(cx: &App) -> Entity<Contacts> {
        cx.global::<Handle>().0.clone()
    }

    /// Looks into the address book from now on, or no more. The system may ask the user first.
    pub fn turn(on: bool, cx: &mut App) {
        settings::change(cx, |settings| settings.contacts = Some(on));
        Contacts::of(cx).update(cx, |contacts, cx| contacts.read(cx));
    }

    /// Whether to propose it: nobody has said yes or no.
    pub fn is_open_question(cx: &App) -> bool {
        cx.global::<Settings>().contacts.is_none() && matches!(Contacts::of(cx).read(cx).access, Access::Unasked | Access::Open)
    }

    /// Looks whether the system lets the app in now, or no more.
    pub fn ask_again(&mut self, cx: &mut Context<Contacts>) {
        if system::access() != self.access {
            self.read(cx);
        }
    }

    /// Reads it anew, or forgets it when it is turned off.
    pub fn read(&mut self, cx: &mut Context<Contacts>) {
        let on = cx.global::<Settings>().contacts == Some(true) && self.access != Access::None;
        let engine = Post::of(cx).read(cx).engine.clone();
        let reading = cx.background_spawn(async move {
            let book = if on { system::read() } else { Book::default() };
            let access = system::access();
            let people: Vec<Address> = book.people.iter().flat_map(|person| person.emails.iter().map(|email| Address::new(&person.name, email.trim()))).collect();
            let groups: Vec<_> = book.groups.iter().map(|group| (group.name.clone(), group.people.clone())).collect();
            if let Err(error) = engine.set_known(&people, &groups) {
                eprintln!("betterletter: {error}");
            }
            (book, access)
        });
        self._reading = cx.spawn(async move |this, cx| {
            let (book, access) = reading.await;
            let _ = this.update(cx, |this, cx| {
                this.access = access;
                this.people = (access == Access::Open && on).then_some(book.people.len());
                this.groups = book.groups;
                this.groups.retain(|group| !group.people.is_empty());
                this.groups.sort_by_cached_key(|group| fold(&group.name));
                this.faces = book.people.into_iter().flat_map(|person| person.emails.into_iter().filter_map(move |email| Some((email.trim().to_lowercase(), person.picture.clone()?)))).collect();
                this.listen(on && access == Access::Open, cx);
                cx.notify();
            });
        });
    }

    fn listen(&mut self, on: bool, cx: &mut Context<Contacts>) {
        if on == self._listening.is_some() {
            return;
        }
        let (tell, told) = async_channel::unbounded();
        self._listening = system::listen(tell).filter(|_| on).map(|listener| {
            let again = cx.spawn(async move |this, cx| {
                while told.recv().await.is_ok() {
                    cx.background_executor().timer(PAUSE).await;
                    while told.try_recv().is_ok() {}
                    if this.update(cx, |this: &mut Contacts, cx| this.read(cx)).is_err() {
                        break;
                    }
                }
            });
            (listener, again)
        });
    }

    pub fn face(&self, email: &str) -> Option<ImageSource> {
        // Few have any, and this is asked for every line that is drawn.
        if self.faces.is_empty() {
            return None;
        }
        self.faces.get(&email.to_lowercase()).map(|face| ImageSource::Image(face.clone()))
    }

    /// The groups `typed` may mean, by the beginning of any word of their names.
    pub fn groups_like(&self, typed: &str) -> Vec<Group> {
        let typed = fold(typed.trim());
        if typed.is_empty() {
            return Vec::new();
        }
        self.groups.iter().filter(|group| begins(&fold(&group.name), &typed)).cloned().collect()
    }
}

fn begins(name: &str, typed: &str) -> bool {
    name.starts_with(typed) || name.match_indices(' ').any(|(at, space)| name[at + space.len()..].starts_with(typed))
}

/// A picture of a person as the address book keeps it, if it is of a kind the app draws.
#[cfg_attr(not(any(test, feature = "demo", target_os = "macos")), expect(dead_code))]
pub fn picture(bytes: Vec<u8>) -> Option<Arc<Image>> {
    let format = match bytes.as_slice() {
        [0x89, b'P', b'N', b'G', ..] => ImageFormat::Png,
        [0xff, 0xd8, 0xff, ..] => ImageFormat::Jpeg,
        [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => ImageFormat::Tiff,
        [b'G', b'I', b'F', b'8', ..] => ImageFormat::Gif,
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => ImageFormat::Webp,
        _ => return None,
    };
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

/// The addresses of a group that mail can go to, each once.
pub fn members(group: &Group) -> Vec<Address> {
    let mut members: Vec<Address> = Vec::new();
    for person in group.people.iter().filter(|person| address::valid(&person.email)) {
        if !members.iter().any(|known| known.same(&person.email)) {
            members.push(person.clone());
        }
    }
    members
}

/// What a card may not hold as it is.
fn escaped(text: &str) -> String {
    text.replace('\\', "\\\\").replace(',', "\\,").replace(';', "\\;").replace(['\r', '\n'], " ")
}

/// The family name and the others, as most of Europe writes them.
fn names(name: &str) -> (String, String) {
    if let Some((family, given)) = name.split_once(',') {
        return (family.trim().to_string(), given.trim().to_string());
    }
    match name.trim().rsplit_once(' ') {
        Some((given, family)) => (family.to_string(), given.trim().to_string()),
        None => (String::new(), name.trim().to_string()),
    }
}

fn card(address: &Address) -> String {
    let (family, given) = names(&address.name);
    let full = if address.name.trim().is_empty() { address.email.clone() } else { address.name.trim().to_string() };
    [
        "BEGIN:VCARD".to_string(),
        "VERSION:3.0".into(),
        format!("N:{};{};;;", escaped(&family), escaped(&given)),
        format!("FN:{}", escaped(&full)),
        format!("EMAIL;TYPE=INTERNET:{}", escaped(&address.email)),
        "END:VCARD".into(),
        String::new(),
    ]
    .join("\r\n")
}

/// Opens the person as a card; the address book asks the user before it keeps it.
pub fn add(address: &Address, cx: &App) -> Result<(), Error> {
    let folder = std::env::temp_dir().join("BetterLetter");
    let path = folder.join(format!("{}.vcf", crate::ui::reader::file_name(address.display())));
    std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(&path, card(address))).map_err(|error| Error::file(&path, error))?;
    crate::files::open(&path, cx);
    Ok(())
}

#[cfg(test)]
mod tests {
    use betterletter_core::Address;

    use super::{Group, begins, card, members, names, picture};

    #[test]
    fn a_group_is_found_by_any_word_of_its_name_and_counts_each_once() {
        assert!(begins("zespol latarni", "zes") && begins("zespol latarni", "lat") && !begins("zespol latarni", "arni"));
        let person = |name: &str, email: &str| Address::new(name, email);
        let group = Group { name: "Zespół".into(), people: vec![person("Ola", "ola@example.com"), person("", "OLA@example.com"), person("Bez adresu", "brak"), person("Jan", "jan@example.com")] };
        assert_eq!(members(&group).iter().map(|member| member.email.as_str()).collect::<Vec<_>>(), ["ola@example.com", "jan@example.com"]);
    }

    #[test]
    fn only_pictures_the_app_draws_are_kept() {
        assert!(picture(b"\x89PNG\r\n".to_vec()).is_some() && picture(b"\xff\xd8\xff\xe0".to_vec()).is_some());
        assert!(picture(b"\0\0\0\x24ftypheic".to_vec()).is_none() && picture(Vec::new()).is_none());
    }

    #[test]
    fn a_card_has_the_names_apart_and_nothing_that_breaks_it() {
        assert_eq!(names("Jan Maria Kowalski"), ("Kowalski".into(), "Jan Maria".into()));
        assert_eq!(names("Kowalski, Jan"), ("Kowalski".into(), "Jan".into()));
        assert_eq!(names("Biuro"), (String::new(), "Biuro".into()));
        let card = card(&Address::new("Anna; DROP\r\nNOTE:x", "anna@example.org"));
        assert!(card.contains("FN:Anna\\; DROP  NOTE:x\r\n") && card.contains("EMAIL;TYPE=INTERNET:anna@example.org\r\n") && card.ends_with("END:VCARD\r\n"));
        assert!(super::card(&Address::new("", "anna@example.org")).contains("FN:anna@example.org\r\n"));
    }
}
