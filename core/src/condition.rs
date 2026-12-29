//! What rules and smart mailboxes ask of a message, and what rules do with it.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::address::Address;
use crate::model::{Color, FolderId};

pub type SmartId = i64;
pub type RuleId = i64;

/// The part or the trait of a message a condition is about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    From,
    To,
    Cc,
    /// To, Cc or Bcc.
    Recipient,
    #[default]
    Subject,
    Content,
    /// Anywhere in it, or whatever else a search can ask: `from:anna has:attachment`.
    Message,
    /// Any header: `X-Name: text`.
    Header,
    List,
    Date,
    /// When the user last looked at it.
    Viewed,
    Account,
    Folder,
    Attachments,
    FileName,
    FileKind,
    Size,
    Priority,
    Flag,
    Unread,
    Answered,
    Forwarded,
    Junk,
    Signed,
    Encrypted,
    Category,
    /// The sender is a VIP.
    Vip,
    /// The sender is in the address book.
    Known,
    /// The sender is in a group of the address book, by its name.
    Group,
    /// The user wrote to the sender before.
    Met,
    /// To or Cc has the user's full name.
    FullName,
    Every,
}

impl What {
    pub const ALL: [What; 32] = [
        What::From,
        What::To,
        What::Cc,
        What::Recipient,
        What::Subject,
        What::Content,
        What::Message,
        What::Header,
        What::List,
        What::Date,
        What::Viewed,
        What::Account,
        What::Folder,
        What::Attachments,
        What::FileName,
        What::FileKind,
        What::Size,
        What::Priority,
        What::Flag,
        What::Unread,
        What::Answered,
        What::Forwarded,
        What::Junk,
        What::Signed,
        What::Encrypted,
        What::Category,
        What::Vip,
        What::Known,
        What::Group,
        What::Met,
        What::FullName,
        What::Every,
    ];

    /// What can be asked about it, the usual question first.
    pub fn tests(self) -> &'static [Test] {
        match self.value() {
            Value::Text if self == What::Message => &[Test::Contains, Test::Lacks],
            Value::Text => &[Test::Contains, Test::Lacks, Test::Begins, Test::Ends, Test::Is, Test::IsNot],
            Value::Days => &[Test::Within, Test::Beyond],
            Value::Megabytes => &[Test::Above, Test::Below],
            Value::Account | Value::Folder | Value::Priority | Value::Color | Value::Category | Value::Group => &[Test::Is, Test::IsNot],
            Value::Nothing if self == What::Every => &[Test::Yes],
            Value::Nothing => &[Test::Yes, Test::No],
        }
    }

    /// What the condition compares with.
    pub fn value(self) -> Value {
        match self {
            What::From | What::To | What::Cc | What::Recipient | What::Subject | What::Content | What::Message | What::Header | What::List | What::FileName | What::FileKind => Value::Text,
            What::Date | What::Viewed => Value::Days,
            What::Account => Value::Account,
            What::Folder => Value::Folder,
            What::Size => Value::Megabytes,
            What::Priority => Value::Priority,
            What::Flag => Value::Color,
            What::Category => Value::Category,
            What::Group => Value::Group,
            _ => Value::Nothing,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value {
    Nothing,
    Text,
    Days,
    Megabytes,
    Account,
    Folder,
    Priority,
    /// A colour's name, or nothing for any flag.
    Color,
    Category,
    Group,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Test {
    #[default]
    Contains,
    Lacks,
    Begins,
    Ends,
    Is,
    IsNot,
    /// In the last so many days.
    Within,
    /// Longer ago than that.
    Beyond,
    Above,
    Below,
    Yes,
    No,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Condition {
    pub what: What,
    pub test: Test,
    /// As typed or chosen: a text, a number of days, the id of a folder, the name of a colour.
    #[serde(default)]
    pub value: String,
}

impl Condition {
    pub fn new(what: What, test: Test, value: impl Into<String>) -> Condition {
        Condition { what, test, value: value.into() }
    }

    /// Whether there is enough of it to ask.
    pub fn is_complete(&self) -> bool {
        match self.what.value() {
            Value::Nothing | Value::Color => true,
            Value::Text if self.what == What::Header => self.value.split_once(':').is_some_and(|(name, value)| !name.trim().is_empty() && !value.trim().is_empty()),
            Value::Days | Value::Megabytes | Value::Account | Value::Folder => self.value.trim().parse::<i64>().is_ok(),
            _ => !self.value.trim().is_empty(),
        }
    }
}

/// Conditions of which all or any have to hold.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Conditions {
    /// All of them; otherwise one is enough.
    pub all: bool,
    pub list: Vec<Condition>,
}

/// A mailbox that shows whatever fits its conditions, wherever it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Smart {
    #[serde(skip)]
    pub id: SmartId,
    pub name: String,
    pub conditions: Conditions,
    /// Looks into the trash and the junk too.
    #[serde(default)]
    pub trash: bool,
    #[serde(default)]
    pub sent: bool,
}

/// What to do with new messages that fit.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    #[serde(skip)]
    pub id: RuleId,
    pub name: String,
    #[serde(default)]
    pub off: bool,
    pub conditions: Conditions,
    pub actions: Vec<Action>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Move(FolderId),
    Copy(FolderId),
    Archive,
    Junk,
    Delete,
    Read,
    Flag(Color),
    /// Colours the line in the list.
    Paint(Color),
    /// The name of a system sound.
    Sound(String),
    /// The icon in the Dock jumps.
    Bounce,
    /// A notice, even where the settings ask for none.
    Notify,
    Reply(String),
    Forward {
        to: Vec<Address>,
        text: String,
    },
    Redirect(Vec<Address>),
    Script(PathBuf),
    /// Later rules leave the message alone.
    Stop,
}

impl Action {
    /// Whether everything it needs was given.
    pub fn is_complete(&self) -> bool {
        match self {
            Action::Move(folder) | Action::Copy(folder) => *folder > 0,
            Action::Reply(text) => !text.trim().is_empty(),
            Action::Forward { to, .. } | Action::Redirect(to) => !to.is_empty(),
            Action::Script(path) => !path.as_os_str().is_empty(),
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_trait_offers_a_question_and_knows_when_it_is_complete() {
        for what in What::ALL {
            assert!(!what.tests().is_empty(), "{what:?}");
            let empty = Condition::new(what, what.tests()[0], "");
            assert_eq!(empty.is_complete(), matches!(what.value(), Value::Nothing | Value::Color), "{what:?}");
        }
        assert!(Condition::new(What::Header, Test::Contains, "X-Spam-Level: ***").is_complete());
        assert!(!Condition::new(What::Header, Test::Contains, "X-Spam-Level").is_complete());
        assert!(!Condition::new(What::Date, Test::Within, "seven").is_complete());
    }

    #[test]
    fn a_rule_survives_being_stored() {
        let rule = Rule {
            name: "Faktury".into(),
            conditions: Conditions { all: true, list: vec![Condition::new(What::Subject, Test::Contains, "faktura"), Condition::new(What::Vip, Test::No, "")] },
            actions: vec![Action::Flag(Color::Green), Action::Forward { to: vec![Address::new("Ola", "ola@example.com")], text: String::new() }, Action::Stop],
            ..Rule::default()
        };
        let stored = serde_json::to_string(&rule).unwrap();
        assert_eq!(serde_json::from_str::<Rule>(&stored).unwrap(), rule, "{stored}");
    }
}
