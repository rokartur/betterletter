//! The second connection of an account: it stays in the inbox and says when something happens there.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::Inner;
use super::link::{Line, Link, backoff, connect};
use super::options::Check;
use super::worker::{Command, Job};
use crate::error::{Error, Result};
use crate::model::{Account, FolderId, Role};

/// Servers end an IDLE after half an hour and some routers forget a silent connection after ten minutes.
const PATIENCE: Duration = Duration::from_secs(9 * 60);

pub(super) fn run(inner: Arc<Inner>, account: Account, link: Arc<Link>) {
    let mut failures = 0;
    while !link.stopped() {
        // The user may want new mail only every so often or no traffic at all, and may change their mind.
        if inner.options().check != Check::Always || inner.online().is_err() {
            link.pause(Duration::from_secs(3600));
            continue;
        }
        let result = watch(&inner, &account, &link, &mut failures);
        link.watching.store(false, Ordering::Relaxed);
        match result {
            Err(Error::Paused) => {}
            Err(error) if error.is_temporary() => {
                failures += 1;
                // The other connection most likely went the same way, which it would only find out when it is used.
                if let Some(inbox) = inbox(&inner, &account).ok().flatten() {
                    link.tell(Command::Do(Job::Sync(inbox, false)));
                }
                link.pause(backoff(failures));
            }
            // No IDLE, or a sign-in the other connection is about to complain about too.
            _ => return,
        }
    }
}

fn inbox(inner: &Inner, account: &Account) -> Result<Option<FolderId>> {
    Ok(inner.store.synced(account.id)?.into_iter().find(|(_, role)| *role == Some(Role::Inbox)).map(|(id, _)| id))
}

fn watch(inner: &Arc<Inner>, account: &Account, link: &Link, failures: &mut u32) -> Result<()> {
    let mut client = connect(inner, account, link, Line::Watch)?;
    if !client.can("IDLE") {
        client.sign_out();
        return Ok(());
    }
    let Some(inbox) = inbox(inner, account)? else { return Err(Error::Protocol("no inbox".into())) };
    let path = inner.store.spot(inbox)?.map_or_else(|| "INBOX".into(), |(path, _)| path);
    client.select(&path)?;
    link.watching.store(true, Ordering::Relaxed);
    // Whatever came while nobody watched.
    link.tell(Command::Do(Job::Sync(inbox, false)));
    loop {
        if client.idle(PATIENCE)? {
            link.tell(Command::Do(Job::Sync(inbox, false)));
        }
        *failures = 0;
        if link.stopped() {
            return Ok(());
        }
        if inner.options().check != Check::Always {
            client.sign_out();
            return Err(Error::Paused);
        }
    }
}
