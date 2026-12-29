//! Mail on its way out of the list: to a mailbox of the sidebar, into a message being written, or out of the window,
//! where every message becomes a file.

use std::time::{Duration, Instant};

use betterletter_core::{Conversation, Error, MessageId};
use gpui_kit::component::{Icon, IconName, Sizable as _, WindowExt as _};
use gpui_kit::*;

use super::MailList;
use crate::errors::explain;
use crate::post::{Post, subject_of};
use crate::ui::Ghost;
use crate::ui::icons::AppIcon;
use crate::ui::reader::file_name;
use crate::ui::toast::toast;
use crate::{files, share, tr};

/// How many messages leave the window at once.
const MANY: usize = 100;
/// Up to this size they are asked for as soon as a drag starts. More waits until it leaves the window, as most drags end
/// at a mailbox.
const LIGHT: u64 = 2 << 20;
/// How long a drag stands still at the edge of the window for what is not here yet.
const PATIENCE: Duration = Duration::from_millis(1200);

/// A line of the list; the whole choice comes along when it is part of one.
pub struct Dragging {
    list: WeakEntity<MailList>,
    key: i64,
}

/// Why no files left the window.
struct Kept;

impl Dragging {
    pub(super) fn new(list: WeakEntity<MailList>, key: i64) -> Dragging {
        Dragging { list, key }
    }

    pub fn conversations(&self, cx: &App) -> Vec<Conversation> {
        self.list.read_with(cx, |list, cx| list.targets(self.key, cx)).unwrap_or_default()
    }

    /// What hangs on the pointer from now on.
    pub(super) fn begin(&self, grip: Point<Pixels>, cx: &mut App) -> Entity<Ghost> {
        let conversations = self.conversations(cx);
        let messages = messages(&conversations);
        if messages.len() <= MANY && conversations.iter().map(|conversation| conversation.size).sum::<u64>() <= LIGHT {
            ask(&messages, cx);
        }
        let (icon, name) = match conversations.as_slice() {
            [one] => (AppIcon::Mail, subject_of(&one.subject, one.seal)),
            many => (AppIcon::Mails, tr!("list.conversations", count = many.len())),
        };
        Ghost::new(Some(icon.into()), name, grip, cx)
    }

    /// What the Finder and other programs get: every message as it travelled, named by its subject.
    pub(super) fn files(&self, window: &mut Window, cx: &mut App) -> Option<ExternalDragPayload> {
        let messages = messages(&self.conversations(cx));
        if messages.len() > MANY {
            tell(tr!("list.drag_many", count = MANY), window, cx);
            return None;
        }
        ask(&messages, cx);
        let until = Instant::now() + PATIENCE;
        let post = Post::of(cx).read(cx);
        let here = |id: MessageId| {
            // The system wants the files now or never.
            while post.engine.source(id).is_none() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
            post.engine.source(id)
        };
        let Some(sources) = messages.iter().map(|id| Some((*id, here(*id)?))).collect::<Option<Vec<_>>>() else {
            tell(tr!("list.drag_early"), window, cx);
            return None;
        };
        let copy = || -> Result<Vec<_>, Error> {
            let folder = share::folder().map_err(|error| Error::file(&std::env::temp_dir(), error))?;
            sources
                .into_iter()
                .map(|(id, source)| {
                    let subject = post.engine.store().message(id)?.map(|message| subject_of(&message.subject, message.seal)).unwrap_or_default();
                    let path = files::free_path(&folder, &format!("{}.eml", file_name(&subject)));
                    files::save(&source, &path)?;
                    Ok((path, false))
                })
                .collect()
        };
        match copy() {
            Ok(paths) => Some(ExternalDragPayload::Files(FileDragPaths::new(paths))),
            Err(error) => {
                tell(explain(&error).into(), window, cx);
                None
            }
        }
    }
}

fn messages(conversations: &[Conversation]) -> Vec<MessageId> {
    conversations.iter().flat_map(|conversation| conversation.messages.iter().copied()).collect()
}

/// Has those brought here that are not yet.
fn ask(messages: &[MessageId], cx: &App) {
    let engine = &Post::of(cx).read(cx).engine;
    for id in messages.iter().filter(|id| engine.source(**id).is_none()) {
        // Whoever drags hears of a failure at the edge of the window.
        let _ = engine.fetch_source(*id);
    }
}

fn tell(text: SharedString, window: &mut Window, cx: &mut App) {
    let note = toast(text, |_, _| Icon::new(IconName::Info).with_size(px(16.)).into_any_element());
    window.push_notification(note.id::<Kept>(), cx);
}
