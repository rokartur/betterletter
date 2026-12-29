//! Searches on the servers, for what is not on this computer. Each account gets a connection of its own for it, so that
//! a slow search holds nothing up.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::worker::headers;
use super::{Event, Inner};
use crate::error::Result;
use crate::imap::Client;
use crate::model::{Account, AccountId, FolderId, MessageId, Role, Scope};
use crate::query::Query;

/// The newest results of a folder; whoever needs more narrows the search.
const RESULTS: usize = 200;

/// Connections kept for the next search, which often follows soon.
#[derive(Default)]
pub(super) struct Idle(Mutex<HashMap<AccountId, (Client, Instant)>>);

impl Idle {
    fn take(&self, account: AccountId) -> Option<Client> {
        let (client, since) = self.0.lock().unwrap().remove(&account)?;
        (since.elapsed() < Duration::from_secs(120)).then_some(client)
    }

    pub fn forget(&self, account: AccountId) {
        self.0.lock().unwrap().remove(&account);
    }

    pub fn forget_all(&self) {
        self.0.lock().unwrap().clear();
    }
}

/// Searches in these folders, or in all that `scope` does not leave out.
pub(super) fn start(inner: &Arc<Inner>, text: &str, scope: &Scope, only: Option<Vec<FolderId>>) -> Result<usize> {
    let round = inner.searches.fetch_add(1, Ordering::SeqCst) + 1;
    if inner.online().is_err() {
        return Ok(0);
    }
    let mut accounts = Vec::new();
    for account in inner.store.accounts()? {
        if account.off || account.keeps_mail_here() || scope.account.is_some_and(|only| only != account.id) {
            continue;
        }
        let folders = inner.store.synced(account.id)?;
        let folders: Vec<FolderId> = match &only {
            Some(only) => folders.iter().map(|(folder, _)| *folder).filter(|folder| only.contains(folder)).collect(),
            None => {
                // Gmail's All Mail has everything but the junk and the trash.
                let all = folders.iter().any(|(_, role)| *role == Some(Role::All));
                let looked = |role: Option<Role>| match role {
                    Some(Role::Junk) => scope.junk,
                    Some(Role::Trash) => scope.trash,
                    Some(Role::All) => true,
                    _ => !all,
                };
                folders.iter().filter(|(_, role)| looked(*role)).map(|(folder, _)| *folder).collect()
            }
        };
        if !folders.is_empty() {
            accounts.push((account, folders));
        }
    }
    let count = accounts.len();
    for (account, folders) in accounts {
        let (inner_too, text) = (inner.clone(), text.to_string());
        inner.spawn(format!("search in {}", account.id), move || {
            let inner = inner_too;
            let failure = search(&inner, &account, &folders, &text, round).err();
            if inner.searches.load(Ordering::SeqCst) == round {
                inner.emit(Event::Found { account: account.id, query: text, messages: Vec::new(), done: true, failure });
            }
        });
    }
    Ok(count)
}

fn search(inner: &Inner, account: &Account, folders: &[FolderId], text: &str, round: u64) -> Result<()> {
    let query = Query::parse(text);
    if query.0.is_empty() {
        return Ok(());
    }
    let mut client = match inner.idle.take(account.id).and_then(|mut client| client.noop().ok().map(|_| client)) {
        Some(client) => client,
        None => connect(inner, account)?,
    };
    for folder in folders.iter().copied() {
        if inner.searches.load(Ordering::SeqCst) != round {
            return Ok(());
        }
        let Some((path, _)) = inner.store.spot(folder)? else { continue };
        if client.select(&path)?.messages == 0 {
            continue;
        }
        let mut uids = client.search_query(&query)?;
        uids.drain(..uids.len().saturating_sub(RESULTS));
        let known = inner.store.rows(folder, &uids)?;
        let mut messages: Vec<MessageId> = known.iter().map(|(_, id)| *id).collect();
        uids.retain(|uid| !known.iter().any(|(own, _)| own == uid));
        for uids in uids.chunks(100) {
            let arrived = headers(&mut client, uids)?;
            messages.extend(inner.store.arrive(account.id, folder, &arrived)?.into_iter().map(|(id, _)| id));
        }
        if !messages.is_empty() && inner.searches.load(Ordering::SeqCst) == round {
            inner.emit(Event::Found { account: account.id, query: text.to_string(), messages, done: false, failure: None });
        }
    }
    if inner.online().is_ok() {
        inner.idle.0.lock().unwrap().insert(account.id, (client, Instant::now()));
    }
    Ok(())
}

/// A connection of its own for something that takes long.
pub(super) fn connect(inner: &Inner, account: &Account) -> Result<Client> {
    inner.online()?;
    let secret = inner.keys.secret(account)?;
    let mut client = Client::connect(&account.imap, &account.accepted)?;
    client.sign_in(&account.imap.user, &secret)?;
    Ok(client)
}
