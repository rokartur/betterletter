//! What the user does to conversations, from whichever view: one place that knows how each act changes the mail, what
//! the toast says, and how to take it back.

use betterletter_core::store::{Change, Undo};
use betterletter_core::{Color, Conversation, Error, Flags, FolderId, MessageId, Place, Role};
use gpui_kit::{App, SharedString};
use rust_i18n::t;

use crate::dates;
use crate::post::{Post, account_name};
use crate::settings::{Discard, Settings};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Archive,
    Trash,
    Junk,
    /// Back to the inbox, from the archive, the trash or the junk.
    Inbox,
    Move(FolderId),
    Copy(FolderId),
    /// For good, from the trash.
    Delete,
    Flag(Option<Color>),
    Read(bool),
    Mute(bool),
    /// Back to the top of the inbox at this time; None forgets about it.
    Remind(Option<i64>),
    /// Down from the top of the inbox, where a reminder or a lack of answers put it.
    Lower,
}

impl Act {
    /// The act that puts mail away as the settings say.
    pub fn discard(cx: &App) -> Act {
        match cx.global::<Settings>().discard {
            Discard::Trash => Act::Trash,
            Discard::Archive => Act::Archive,
        }
    }

    /// The messages of a line the act is for. A flag, an unread mark or a reminder goes on the newest one alone, as it is
    /// what the user sees of the conversation first; taking them off is for all.
    fn messages(self, conversation: &Conversation) -> Vec<MessageId> {
        match self {
            Act::Flag(Some(_)) | Act::Read(false) | Act::Remind(Some(_)) => conversation.messages.last().copied().into_iter().collect(),
            _ => conversation.messages.clone(),
        }
    }
}

/// What an act left behind.
pub struct Done {
    pub undo: Undo,
    /// For the toast; None for acts whose effect is in plain sight.
    pub text: Option<SharedString>,
}

/// Does `act` to the lines' messages.
pub fn act(act: Act, conversations: &[Conversation], cx: &App) -> Result<Done, Error> {
    let post = Post::of(cx).read(cx);
    let messages: Vec<MessageId> = conversations.iter().flat_map(|conversation| act.messages(conversation)).collect();
    let engine = &post.engine;
    let undo = match act {
        Act::Archive => engine.shelve(&messages, Role::Archive),
        Act::Trash => engine.shelve(&messages, Role::Trash),
        Act::Junk => engine.shelve(&messages, Role::Junk),
        Act::Inbox => engine.shelve(&messages, Role::Inbox),
        Act::Move(folder) => engine.transfer(&messages, folder, false),
        Act::Copy(folder) => engine.transfer(&messages, folder, true),
        Act::Delete => engine.change(&messages, Change::Delete),
        Act::Flag(color) => engine.change(&messages, Change::Flag(color)),
        Act::Read(on) => engine.change(&messages, if on { Change::Add(Flags::SEEN) } else { Change::Remove(Flags::SEEN) }),
        Act::Mute(on) => engine.mute(&messages, on),
        Act::Remind(at) => engine.remind(&messages, at),
        Act::Lower => engine.change(&messages, Change::Lower),
    }?;
    let count = conversations.len();
    let role = |role: Role| Some(post.name(&Place::Role(role), cx).to_string());
    let place = match act {
        Act::Archive => role(Role::Archive),
        Act::Trash => role(Role::Trash),
        Act::Junk => role(Role::Junk),
        Act::Inbox => role(Role::Inbox),
        Act::Move(folder) | Act::Copy(folder) => {
            let name = post.name(&Place::Folder(folder), cx);
            // In another account a mailbox of the same name is easily taken for one's own.
            let other = post.folder(folder).filter(|folder| conversations.iter().any(|conversation| conversation.account != folder.account)).and_then(|folder| post.account(folder.account));
            Some(other.map_or_else(|| name.to_string(), |account| format!("{name} – {}", account_name(account))))
        }
        _ => None,
    };
    let text = match (act, place) {
        (Act::Copy(_), Some(place)) if count == 1 => Some(t!("act.copied_one", place = place)),
        (Act::Copy(_), Some(place)) => Some(t!("act.copied", count = count, place = place)),
        (_, Some(place)) if count == 1 => Some(t!("act.moved_one", place = place)),
        (_, Some(place)) => Some(t!("act.moved", count = count, place = place)),
        (Act::Mute(true), None) => Some(t!("act.muted")),
        (Act::Mute(false), None) => Some(t!("act.unmuted")),
        (Act::Remind(Some(at)), None) => Some(t!("act.remind", time = dates::long(at, &dates::now()))),
        _ => None,
    };
    Ok(Done { undo, text: text.map(|text| text.to_string().into()) })
}

#[cfg(test)]
mod tests {
    use betterletter_core::{Color, Conversation};

    use super::Act;

    #[test]
    fn a_flag_goes_on_the_newest_message_and_comes_off_all() {
        let conversation = Conversation { messages: vec![1, 2, 3], ..Conversation::default() };
        assert_eq!(Act::Flag(Some(Color::Green)).messages(&conversation), [3]);
        assert_eq!(Act::Flag(None).messages(&conversation), [1, 2, 3]);
        assert_eq!(Act::Archive.messages(&conversation), [1, 2, 3]);
        assert_eq!(Act::Remind(Some(1)).messages(&conversation), [3]);
    }
}
