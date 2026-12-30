//! The mail engine of BetterLetter: it finds a mailbox's servers, signs in, keeps a local copy of the mail in step with them
//! over IMAP, and sends over SMTP. It has no UI; the app reads the local copy and listens to `Event`s.

pub mod about;
pub mod address;
pub mod asn1;
pub mod category;
pub mod compose;
pub mod condition;
pub mod detect;
pub mod discovery;
pub mod dns;
pub mod engine;
pub mod error;
#[cfg(any(test, feature = "fake"))]
pub mod fake;
pub mod find;
pub mod html;
pub mod http;
pub mod ics;
pub mod imap;
pub mod junk;
pub mod keyring;
pub mod marks;
pub mod mbox;
pub mod mime;
pub mod model;
pub mod net;
pub mod oauth;
pub mod page;
pub mod pop;
pub mod provider;
pub mod query;
pub mod readable;
pub mod secrets;
pub mod smime;
pub mod smtp;
pub mod store;
pub mod x509;
pub mod zip;

pub use address::Address;
pub use category::Category;
pub use condition::{Action, Condition, Conditions, Rule, RuleId, Smart, SmartId, Test, Value, What};
pub use error::{Certificate, Distrust, Error, Reason, Result, Said, Trouble};
pub use model::*;
pub use provider::{Protocol, Provider, Security, Server, Servers, SignIn};
