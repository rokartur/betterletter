//! What the store keeps and the app shows.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::address::Address;
use crate::category::Category;
use crate::condition::SmartId;
use crate::error::Error;
use crate::mime::Unsubscribe;
use crate::provider::{Protocol, Provider, Server, SignIn};

pub type AccountId = i64;
pub type FolderId = i64;
pub type MessageId = i64;
pub type ThreadId = i64;
pub type AttachmentId = i64;
pub type DraftId = i64;

/// A mailbox the user added. Its password or token is in the keychain, not here.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    #[serde(skip)]
    pub id: AccountId,
    pub email: String,
    /// The name recipients see.
    #[serde(default)]
    pub name: String,
    /// What the sidebar calls the account; the address when empty.
    #[serde(default)]
    pub label: String,
    pub provider: Provider,
    #[serde(default)]
    pub protocol: Protocol,
    /// Where mail comes from, over IMAP or POP.
    pub imap: Server,
    pub smtp: Server,
    pub sign_in: SignIn,
    #[serde(default)]
    pub signatures: Vec<Signature>,
    #[serde(default)]
    pub signing: Signing,
    /// Other addresses that arrive here and can be sent from.
    #[serde(default)]
    pub aliases: Vec<Address>,
    /// Fingerprints of certificates the user accepted though the system does not trust them.
    #[serde(default)]
    pub accepted: Vec<String>,
    /// The user turned the account off: its mail stays here, hidden, and nothing is asked of the servers.
    #[serde(default)]
    pub off: bool,
    #[serde(default)]
    pub files: FilesAhead,
    /// Folders the user gave a role, by their path, over what the server says.
    #[serde(default)]
    pub roles: Vec<(Role, String)>,
    /// After how many days the junk and the trash are emptied; never without a number.
    #[serde(default)]
    pub junk_days: Option<u32>,
    #[serde(default)]
    pub trash_days: Option<u32>,
    /// For POP accounts: how many days the server keeps what was fetched; for good without a number.
    #[serde(default)]
    pub pop_days: Option<u32>,
}

/// A few lines under a message, with a name to choose it by.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    pub name: String,
    pub text: String,
}

/// Which signature a new message starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Signing {
    None,
    /// The one at this place in the list.
    Fixed(usize),
    /// The next one each time; the number counts them.
    InOrder(usize),
    Random,
}

impl Default for Signing {
    fn default() -> Signing {
        Signing::Fixed(0)
    }
}

/// Which attachments are fetched before anyone asks for them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FilesAhead {
    All,
    /// Those of the last month.
    Recent,
    #[default]
    None,
}

impl Account {
    pub fn title(&self) -> &str {
        if self.label.is_empty() { &self.email } else { &self.label }
    }

    /// Every address mail can be sent from, the account's own first.
    pub fn identities(&self) -> Vec<Address> {
        let mut identities = vec![Address::new(&*self.name, &*self.email)];
        identities.extend(self.aliases.iter().map(|alias| if alias.name.is_empty() { Address::new(&*self.name, &*alias.email) } else { alias.clone() }));
        identities
    }

    /// Its folders are only on this computer: the mailboxes under On My Mac.
    pub fn is_local(&self) -> bool {
        self.provider == Provider::Local
    }

    /// Whether this computer has the only copy: no server to bring in step.
    pub fn keeps_mail_here(&self) -> bool {
        self.is_local() || self.protocol == Protocol::Pop
    }

    pub fn is_me(&self, email: &str) -> bool {
        self.email.eq_ignore_ascii_case(email) || self.aliases.iter().any(|alias| alias.same(email))
    }
}

/// What a folder is for, whatever its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Inbox,
    Drafts,
    Sent,
    Archive,
    Junk,
    Trash,
    /// Gmail's All Mail: every message once more.
    All,
    /// Gmail's Starred and Important: views, not places.
    View,
    /// Messages out of files the user opened. No list has them.
    Opened,
}

impl Role {
    pub const ALL: [Role; 9] = [Role::Inbox, Role::Drafts, Role::Sent, Role::Archive, Role::Junk, Role::Trash, Role::All, Role::View, Role::Opened];

    pub fn name(self) -> &'static str {
        match self {
            Role::Inbox => "inbox",
            Role::Drafts => "drafts",
            Role::Sent => "sent",
            Role::Archive => "archive",
            Role::Junk => "junk",
            Role::Trash => "trash",
            Role::All => "all",
            Role::View => "view",
            Role::Opened => "opened",
        }
    }

    pub fn named(name: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|role| role.name() == name)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Folder {
    pub id: FolderId,
    pub account: AccountId,
    /// As the server spells it.
    pub path: String,
    /// The last part of the path, readable.
    pub name: String,
    /// The folders it is in, outermost first, readable.
    pub parents: Vec<String>,
    /// The nearest of them that is listed.
    pub parent: Option<FolderId>,
    /// Can have folders inside.
    pub nests: bool,
    pub delimiter: Option<char>,
    pub role: Option<Role>,
    /// False for a name that only holds other folders.
    pub selectable: bool,
    pub unread: u32,
    /// Messages on this computer.
    pub total: u32,
    /// Nothing older is left on the server.
    pub complete: bool,
}

/// The state of a message, one bit each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Flags(pub u32);

impl Flags {
    pub const SEEN: Flags = Flags(1);
    pub const STARRED: Flags = Flags(2);
    pub const ANSWERED: Flags = Flags(4);
    pub const DRAFT: Flags = Flags(8);
    pub const DELETED: Flags = Flags(16);
    pub const FORWARDED: Flags = Flags(32);
    pub const JUNK: Flags = Flags(64);
    pub const NOT_JUNK: Flags = Flags(128);
    /// Three bits for the colour of a flag, as RFC 9979 and Apple's Mail have them.
    pub const COLOR_0: Flags = Flags(256);
    pub const COLOR_1: Flags = Flags(512);
    pub const COLOR_2: Flags = Flags(1024);
    /// Nothing new in this conversation is announced.
    pub const MUTED: Flags = Flags(2048);
    pub const REDIRECTED: Flags = Flags(4096);
    /// The user asked to leave the list this came from.
    pub const UNSUBSCRIBED: Flags = Flags(8192);
    /// The star and its colour.
    pub const FLAG: Flags = Flags(2 | 256 | 512 | 1024);

    /// Each bit and the IMAP flag it stands for.
    const NAMES: [(Flags, &str); 14] = [
        (Flags::SEEN, "\\Seen"),
        (Flags::STARRED, "\\Flagged"),
        (Flags::ANSWERED, "\\Answered"),
        (Flags::DRAFT, "\\Draft"),
        (Flags::DELETED, "\\Deleted"),
        (Flags::FORWARDED, "$Forwarded"),
        (Flags::JUNK, "$Junk"),
        (Flags::NOT_JUNK, "$NotJunk"),
        (Flags::COLOR_0, "$MailFlagBit0"),
        (Flags::COLOR_1, "$MailFlagBit1"),
        (Flags::COLOR_2, "$MailFlagBit2"),
        (Flags::MUTED, "$Muted"),
        (Flags::REDIRECTED, "Redirected"),
        (Flags::UNSUBSCRIBED, "$Unsubscribed"),
    ];

    /// The flags `keeps` says yes to, and the ones every server has.
    pub fn kept(keeps: impl Fn(&str) -> bool) -> Flags {
        Flags(Flags::NAMES.iter().filter(|(_, name)| name.starts_with('\\') || keeps(name)).fold(0, |all, (flag, _)| all | flag.0))
    }

    /// The colour of the flag, when there is one.
    pub fn color(self) -> Option<Color> {
        self.has(Flags::STARRED).then(|| Color::ALL.into_iter().find(|color| color.bits() == Flags(self.0 & Flags::FLAG.0)).unwrap_or_default())
    }

    /// With a flag of this colour in place of the one it had, or with none.
    pub fn colored(self, color: Option<Color>) -> Flags {
        self.without(Flags::FLAG).with(color.map(Color::bits).unwrap_or_default())
    }

    pub fn of(names: &[String]) -> Flags {
        let bit = |name: &String| Flags::NAMES.iter().find(|(_, own)| own.eq_ignore_ascii_case(name)).map_or(0, |(flag, _)| flag.0);
        Flags(names.iter().map(bit).fold(0, |all, bit| all | bit))
    }

    pub fn names(self) -> Vec<&'static str> {
        Flags::NAMES.iter().filter(|(flag, _)| self.has(*flag)).map(|(_, name)| *name).collect()
    }

    pub fn has(self, flag: Flags) -> bool {
        self.0 & flag.0 != 0
    }

    pub fn with(self, flags: Flags) -> Flags {
        Flags(self.0 | flags.0)
    }

    pub fn without(self, flags: Flags) -> Flags {
        Flags(self.0 & !flags.0)
    }
}

/// The colours of a flag, in the order Mail lists them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Color {
    #[default]
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Gray,
}

impl Color {
    pub const ALL: [Color; 7] = [Color::Red, Color::Orange, Color::Yellow, Color::Green, Color::Blue, Color::Purple, Color::Gray];

    pub fn name(self) -> &'static str {
        ["red", "orange", "yellow", "green", "blue", "purple", "gray"][self as usize]
    }

    pub fn named(name: &str) -> Option<Color> {
        Color::ALL.into_iter().find(|color| color.name() == name)
    }

    /// The star with the three bits: red is 0, orange 1, up to gray, 6.
    pub fn bits(self) -> Flags {
        Flags(Flags::STARRED.0 | (self as u32) << 8)
    }
}

/// How urgent the sender says a message is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    Low = -1,
    #[default]
    Normal = 0,
    High = 1,
}

impl Priority {
    pub fn of(number: i64) -> Priority {
        match number {
            ..0 => Priority::Low,
            0 => Priority::Normal,
            1.. => Priority::High,
        }
    }
}

/// Why a message came back to the top of the inbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Raise {
    /// The user asked to be reminded.
    Reminder,
    /// Nobody answered it for days.
    FollowUp,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Message {
    pub id: MessageId,
    pub account: AccountId,
    pub folder: FolderId,
    pub thread: ThreadId,
    pub flags: Flags,
    /// Without angle brackets.
    pub message_id: String,
    pub references: Vec<String>,
    pub subject: String,
    pub from: Address,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub reply_to: Vec<Address>,
    /// Seconds since 1970.
    pub date: i64,
    pub size: u64,
    pub snippet: String,
    /// Files listed under the text; pictures inside it are not among them.
    pub attachments: u32,
    pub body: BodyState,
    pub seal: Seal,
    pub unsubscribe: Option<Unsubscribe>,
    pub priority: Priority,
    pub category: Category,
    /// The List-Id of the mailing list it came through.
    pub list: String,
    /// When the user wants to be reminded of it.
    pub remind: Option<i64>,
    /// When and why it came back to the top.
    pub raised: Option<(i64, Raise)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BodyState {
    /// Still on the server.
    #[default]
    Missing,
    Here,
    /// The server does not give it.
    Failed,
    /// The whole message is on this computer, and reading it takes a key.
    Sealed,
}

/// How a message is sealed with S/MIME.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Seal {
    #[default]
    None,
    /// Signed, and open to every reader.
    Signed,
    /// Signed or packed in a way that the words have to be taken out first, for which nobody needs a key.
    Closed,
    /// Only somebody with the right key can read it.
    Encrypted,
}

impl Seal {
    pub fn of(number: i64) -> Seal {
        [Seal::None, Seal::Signed, Seal::Closed, Seal::Encrypted].get(number as usize).copied().unwrap_or_default()
    }

    /// The words have to be taken out before anyone can read them.
    pub fn is_closed(self) -> bool {
        matches!(self, Seal::Closed | Seal::Encrypted)
    }
}

/// A file of a message; `path` once it is on this computer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct File {
    pub id: AttachmentId,
    pub message: MessageId,
    pub section: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub encoding: String,
    pub cid: Option<String>,
    pub inline: bool,
    pub path: Option<PathBuf>,
}

impl File {
    /// An invitation, or an event for the user's calendar.
    pub fn is_calendar(&self) -> bool {
        matches!(self.mime.as_str(), "text/calendar" | "application/ics" | "application/calendar") || self.name.to_ascii_lowercase().ends_with(".ics")
    }
}

/// One line of the message list: the messages of a thread that are in the listed folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Conversation {
    pub thread: ThreadId,
    /// The one message of the line when the list shows messages instead of conversations.
    pub single: Option<MessageId>,
    pub account: AccountId,
    /// Where the newest message is.
    pub folder: FolderId,
    pub subject: String,
    pub snippet: String,
    pub date: i64,
    /// Who wrote, or for sent mail and drafts who gets it, the first first.
    pub people: Vec<Person>,
    /// Who wrote the newest message.
    pub writer: Address,
    /// Who the newest message was sent to: which of the user's addresses, too.
    pub to: Vec<Address>,
    /// The people are recipients.
    pub outgoing: bool,
    /// How the newest message was sent to the user.
    pub addressed: Addressed,
    /// Messages in the whole thread.
    pub count: u32,
    pub unread: bool,
    /// The flag of the newest message that has one.
    pub color: Option<Color>,
    pub answered: bool,
    pub forwarded: bool,
    pub draft: bool,
    pub attachments: bool,
    pub muted: bool,
    /// Someone in it is a VIP.
    pub vip: bool,
    /// The sender of the newest message is blocked.
    pub blocked: bool,
    pub priority: Priority,
    pub category: Category,
    /// How the newest message is sealed.
    pub seal: Seal,
    /// In bytes, of the messages this line stands for.
    pub size: u64,
    pub remind: Option<i64>,
    pub raised: Option<(i64, Raise)>,
    /// The colour a rule gave the line.
    pub paint: Option<Color>,
    /// The messages of the thread this line stands for, the newest last. Actions on the line are for these.
    pub messages: Vec<MessageId>,
}

impl Conversation {
    /// Tells the lines of a list apart: the thread, or for a single message its id below zero.
    pub fn key(&self) -> i64 {
        self.single.map_or(self.thread, |message| -message)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Addressed {
    /// Through a list, a blind copy, or another address.
    #[default]
    Else,
    To,
    Cc,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Person {
    pub address: Address,
    /// The user's own address, shown as `Me`.
    pub me: bool,
    pub unread: bool,
}

/// What the message list shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// The folders of one role in every account, such as all inboxes.
    Role(Role),
    Folder(FolderId),
    /// Everything with a flag, or with one of this colour, wherever it is.
    Flagged(Option<Color>),
    /// Mail from the VIPs, or from one of them, in the inboxes.
    Vip(Option<String>),
    /// What waits for its reminder.
    Reminders,
    Smart(SmartId),
    /// Folders chosen together.
    Several(Vec<FolderId>),
    Search {
        query: String,
        scope: Scope,
    },
}

/// Where a search looks: everywhere but in what was thrown away, unless something here says otherwise.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Scope {
    pub account: Option<AccountId>,
    /// One place, such as the mailbox the search began in.
    pub inside: Option<Box<Place>>,
    pub junk: bool,
    pub trash: bool,
}

/// Narrows what a place lists: a message must fit everything that is on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Filter {
    pub unread: bool,
    pub flagged: bool,
    pub to_me: bool,
    pub cc_me: bool,
    pub attachments: bool,
    pub vip: bool,
    pub today: bool,
    /// Only these accounts, or all when empty.
    pub accounts: Vec<AccountId>,
}

impl Filter {
    pub fn is_on(&self) -> bool {
        *self != Filter::default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    #[default]
    Date,
    From,
    To,
    Subject,
    Size,
    Flag,
    Unread,
    Attachments,
    Mailbox,
    Account,
    Priority,
}

impl Sort {
    pub const ALL: [Sort; 11] = [Sort::Date, Sort::From, Sort::To, Sort::Subject, Sort::Size, Sort::Flag, Sort::Unread, Sort::Attachments, Sort::Mailbox, Sort::Account, Sort::Priority];
}

/// What a list shows of a place and how.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Listing {
    pub place: Place,
    pub filter: Filter,
    pub sort: Sort,
    /// The oldest, the smallest or the first letter first.
    pub ascending: bool,
    /// One line for each message instead of one for each conversation.
    pub single: bool,
    pub category: Option<Category>,
    /// The key of the one line to list, for a window that shows nothing else.
    pub only: Option<i64>,
}

impl Listing {
    pub fn of(place: Place) -> Listing {
        Listing { place, filter: Filter::default(), sort: Sort::Date, ascending: false, single: false, category: None, only: None }
    }
}

/// What a draft came from, for the marks on the message it answers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    New,
    Reply,
    Forward,
    /// Someone else's message sent on as it is.
    Redirect,
}

/// A file on its way out, copied into the app's folder so that moving the original does no harm.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attached {
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub path: PathBuf,
    /// The name by which the quoted HTML shows it as a picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cid: Option<String>,
}

/// What the page behind a link in the text says about itself. It goes along under the line the link is in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    /// Where the link leads.
    pub url: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// The name of the site.
    #[serde(default)]
    pub site: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<CardPicture>,
}

/// The picture of a card, a file of the draft.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardPicture {
    pub cid: String,
    pub width: u32,
    pub height: u32,
}

impl CardPicture {
    /// Whether it stands over the words as wide as the card, and not small beside them, as a logo does.
    pub fn is_wide(&self) -> bool {
        self.width >= 300 && self.width * 10 >= self.height * 14
    }
}

/// The message under a reply or a forward, sent along below the text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quote {
    /// `On 7 December 2026 at 10:00, Jan wrote:`.
    pub intro: String,
    pub html: String,
    pub text: String,
    /// It goes on after the intro as it is, not one level in.
    #[serde(default)]
    pub flat: bool,
}

/// A message being written or waiting to go out.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    #[serde(skip)]
    pub id: DraftId,
    pub account: AccountId,
    pub from: Address,
    #[serde(default)]
    pub to: Vec<Address>,
    #[serde(default)]
    pub cc: Vec<Address>,
    #[serde(default)]
    pub bcc: Vec<Address>,
    #[serde(default)]
    pub subject: String,
    /// The text as typed, with Markdown marks for its looks.
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub quote: Option<Quote>,
    /// What stands under the quote: a signature, where the user wants it there.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub below: String,
    #[serde(default)]
    pub files: Vec<Attached>,
    /// The previews of links in the text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<Card>,
    /// The links the user wants no preview of.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bare: Vec<String>,
    #[serde(default)]
    pub kind: Kind,
    /// The message answered or forwarded.
    #[serde(default)]
    pub source: Option<MessageId>,
    #[serde(default)]
    pub in_reply_to: Option<String>,
    #[serde(default)]
    pub references: Vec<String>,
    /// Its Message-ID once it was first sent, the same for every further try.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// Where answers should go, when not to `from`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reply_to: Vec<Address>,
    #[serde(default)]
    pub priority: Priority,
    /// Sent as text alone, the marks as typed.
    #[serde(default)]
    pub plain: bool,
    /// A rule wrote it, so no other machine should answer.
    #[serde(default)]
    pub automatic: bool,
    /// The message a redirect sends on, byte for byte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<PathBuf>,
    /// Whether it leaves signed, and encrypted, with the certificates in the keychain; None until somebody decides that
    /// for this message, and then it does not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypt: Option<bool>,
    /// A calendar file for the program of whoever gets it: the answer to an invitation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calendar: Option<String>,
}

impl Draft {
    pub fn recipients(&self) -> Vec<&Address> {
        self.to.iter().chain(&self.cc).chain(&self.bcc).collect()
    }

    /// Nothing the user would miss.
    pub fn is_empty(&self) -> bool {
        crate::marks::strip(&self.text).trim().is_empty()
            && self.files.is_empty()
            && self.original.is_none()
            && (self.kind != Kind::New || self.subject.trim().is_empty() && self.recipients().is_empty())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DraftState {
    #[default]
    Editing,
    /// Goes out at this time, in seconds since 1970.
    Queued(i64),
    Sending,
    Failed,
}

/// A message in the outbox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outgoing {
    pub draft: Draft,
    pub state: DraftState,
    /// Why it failed, or why it still waits.
    pub error: Option<Error>,
}

/// Someone the user got mail from or wrote to, or whom the address book knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contact {
    pub address: Address,
    pub weight: i64,
    /// In the address book of this computer.
    pub known: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_and_imap_names_go_both_ways() {
        let names: Vec<String> = ["\\SEEN", "$forwarded", "\\Recent", "custom"].map(String::from).to_vec();
        let flags = Flags::of(&names);
        assert!(flags.has(Flags::SEEN) && flags.has(Flags::FORWARDED) && !flags.has(Flags::STARRED));
        assert_eq!(flags.names(), ["\\Seen", "$Forwarded"]);
        assert_eq!(flags.without(Flags::SEEN).with(Flags::STARRED).names(), ["\\Flagged", "$Forwarded"]);
    }

    #[test]
    fn a_flag_has_one_of_seven_colours() {
        let flags = Flags::of(&["\\Flagged", "$MailFlagBit0", "$MailFlagBit1"].map(String::from));
        assert_eq!(flags.color(), Some(Color::Green));
        assert_eq!(flags.colored(Some(Color::Gray)).names(), ["\\Flagged", "$MailFlagBit1", "$MailFlagBit2"]);
        assert_eq!(flags.with(Flags::SEEN).colored(None), Flags::SEEN);
        // Bits without the flag they colour mean nothing, and seven is no colour.
        assert_eq!(Flags::COLOR_0.color(), None);
        assert_eq!(Flags::FLAG.color(), Some(Color::Red));
        for color in Color::ALL {
            assert_eq!(Flags::SEEN.colored(Some(color)).color(), Some(color));
            assert_eq!(Color::named(color.name()), Some(color));
        }
    }

    #[test]
    fn an_empty_reply_is_empty_but_a_new_message_with_a_subject_is_not() {
        let reply = Draft { kind: Kind::Reply, subject: "Re: x".into(), to: vec![Address::new("", "a@b.pl")], text: " \n".into(), ..Draft::default() };
        assert!(reply.is_empty());
        assert!(!Draft { subject: "x".into(), ..Draft::default() }.is_empty());
        // A point nobody wrote anything behind is nothing yet.
        assert!(Draft { text: crate::marks::typed("- "), ..Draft::default() }.is_empty());
    }
}
