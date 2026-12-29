//! What the app's settings ask of the engine.

use serde::{Deserialize, Serialize};

use crate::condition::Action;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub check: Check,
    pub junk: JunkFilter,
    /// What happens to mail from blocked senders; nothing when `None`.
    pub blocked: Option<Unwanted>,
    pub muted: Muted,
    /// Sent mail nobody answered comes back to the top after three days.
    pub follow_up: bool,
    /// Mail that cannot leave now is tried again by itself.
    pub retry: bool,
    /// What stands over a message a rule forwards, with `{from}`, `{to}`, `{date}` and `{subject}` in it.
    pub forward_intro: String,
    /// What stands on the server in place of a draft that is to be encrypted and cannot be.
    pub draft_note: String,
    /// A search finds encrypted messages by their words once they were opened, for which the words are written down.
    pub search_sealed: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            check: Check::default(),
            junk: JunkFilter::default(),
            blocked: Some(Unwanted::Remove),
            muted: Muted::default(),
            follow_up: true,
            retry: true,
            forward_intro: "Forwarded message\nFrom: {from}\nDate: {date}\nSubject: {subject}\nTo: {to}".into(),
            draft_note: "This draft can only be read on the computer it was written on.".into(),
            search_sealed: false,
        }
    }
}

/// How often the servers are asked for new mail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Check {
    /// They say so themselves, or are asked every few minutes.
    #[default]
    Always,
    /// Every so many minutes.
    Every(u32),
    /// Only when the user asks.
    ByHand,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unwanted {
    /// It stays in the inbox with a mark.
    Mark,
    /// Junk goes to the junk, mail from blocked senders to the trash.
    #[default]
    Remove,
}

/// What happens to new mail in a muted conversation, besides not being announced.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Muted {
    #[default]
    Keep,
    Read,
    Archive,
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct JunkFilter {
    pub on: bool,
    pub action: Unwanted,
    /// Done in place of `action` when there is something in it.
    pub custom: Vec<Action>,
    /// Believe the marks the provider's own filter leaves.
    pub trust: bool,
    /// Never junk: senders in the address book, people the user wrote to, mail to the user's full name.
    pub spare_known: bool,
    pub spare_met: bool,
    pub spare_named: bool,
    /// Before the rules rather than after them.
    pub first: bool,
}

impl Default for JunkFilter {
    fn default() -> JunkFilter {
        JunkFilter { on: true, action: Unwanted::Mark, custom: Vec::new(), trust: true, spare_known: true, spare_met: true, spare_named: true, first: true }
    }
}
