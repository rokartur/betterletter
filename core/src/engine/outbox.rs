//! Sends what waits in the outbox, one message after another.

use std::collections::HashMap;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use super::clock::Clock;
use super::link::backoff;
use super::seals::{Copy, Mail};
use super::worker::{Command, Job};
use super::{Event, Inner};
use crate::address::{ascii_domain, split};
use crate::compose;
use crate::error::{Error, Reason, Result, Said};
use crate::imap::Secret;
use crate::model::{Account, Draft, DraftId, DraftState, Flags, Kind, Role};
use crate::oauth;
use crate::provider::{Provider, SignIn};
use crate::store::Change;
use crate::{http, smtp};

/// How long a server that files its own copy of a sent message gets before this app files one.
const OWN_COPY: i64 = 90;

pub(super) fn run(inner: Arc<Inner>, wake: mpsc::Receiver<()>) {
    let mut failures: HashMap<DraftId, u32> = HashMap::new();
    let mut clock = Clock::default();
    loop {
        clock.tick(&inner);
        let online = inner.online().is_ok();
        match if online { inner.store.take_due(oauth::now()) } else { Ok(None) } {
            Ok(Some(draft)) => {
                inner.emit(Event::Outbox);
                let id = draft.id;
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| deliver(&inner, draft))) {
                    Ok(Ok(())) => {
                        failures.remove(&id);
                        inner.emit(Event::Sent(id));
                    }
                    Ok(Err(error)) if error.is_temporary() && inner.options().retry => {
                        let count = failures.entry(id).or_default();
                        *count += 1;
                        // The first minutes go by quietly: a train in a tunnel is no failure.
                        let at = oauth::now() + backoff(*count + 2).as_secs() as i64;
                        let _ = inner.store.set_draft_state(id, DraftState::Queued(at), Some(&error));
                    }
                    Ok(Err(error)) => {
                        let _ = inner.store.set_draft_state(id, DraftState::Failed, Some(&error));
                        inner.emit(Event::Unsent(id, error));
                    }
                    Err(_) => {
                        let error = Error::Protocol(Reason::Bug.into());
                        let _ = inner.store.set_draft_state(id, DraftState::Failed, Some(&error));
                        inner.emit(Event::Unsent(id, error));
                    }
                }
                inner.emit(Event::Outbox);
            }
            Ok(None) | Err(_) => {
                let next = [if online { inner.store.next_due() } else { Ok(None) }, inner.store.next_reminder()].into_iter().filter_map(|at| at.ok().flatten()).min();
                let due = next.map_or(20, |at| at - oauth::now());
                // Not longer, since the clock on the wall can jump.
                match wake.recv_timeout(Duration::from_secs(due.clamp(1, 20) as u64)) {
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        }
    }
}

fn deliver(inner: &Arc<Inner>, mut draft: Draft) -> Result<()> {
    let account = inner.store.account(draft.account)?.ok_or_else(|| Error::Refused(Reason::AccountGone.into()))?;
    // Every try carries the same id, so that a message that went out twice arrives once.
    let id = match draft.message_id.clone() {
        Some(id) => id,
        None => {
            let id = compose::message_id(&draft.from);
            draft.message_id = Some(id.clone());
            inner.store.save_draft(&mut draft)?;
            id
        }
    };
    let date = oauth::now();
    let Mail { copies, filed } = inner.seal(&draft, &id, date)?;
    hand_over(inner, &account, &draft, &copies)?;

    // It is out. Nothing below may end in the message being sent again.
    let own = account.provider.files_sent_mail();
    let copy = inner.folder_for(&account, Role::Sent).and_then(|sent| inner.store.add_local(account.id, sent, filed, Flags::SEEN, if own { date + OWN_COPY } else { 0 }, own));
    let answered = match draft.kind {
        Kind::Reply => Some(Flags::ANSWERED),
        Kind::Forward => Some(Flags::FORWARDED),
        Kind::Redirect => Some(Flags::REDIRECTED),
        Kind::New => None,
    };
    if let Some((source, flag)) = draft.source.zip(answered) {
        let _ = inner.store.change(&[source], Change::Add(flag));
    }
    inner.store.remove_draft(draft.id)?;
    inner.drop_files(&draft);
    if let Err(error) = copy {
        eprintln!("betterletter: the sent message was not filed: {error}");
    }
    inner.tell(account.id, Command::Do(Job::Upload));
    inner.emit(Event::Mail(account.id));
    Ok(())
}

/// The addresses of a copy as servers spell them, each once.
fn recipients(copy: &Copy) -> Result<Vec<String>> {
    let mut recipients: Vec<String> = Vec::new();
    for address in &copy.to {
        let email = split(&address.email).map(|(local, domain)| format!("{local}@{}", ascii_domain(domain))).ok_or_else(|| Error::Refused(Reason::NotAnAddress(address.email.clone()).into()))?;
        if !recipients.iter().any(|own| own.eq_ignore_ascii_case(&email)) {
            recipients.push(email);
        }
    }
    Ok(recipients)
}

fn hand_over(inner: &Inner, account: &Account, draft: &Draft, copies: &[Copy]) -> Result<()> {
    let ready = copies.iter().map(|copy| Ok((recipients(copy)?, copy))).collect::<Result<Vec<_>>>()?;
    if ready.iter().all(|(recipients, _)| recipients.is_empty()) {
        return Err(Error::Refused(Reason::NoRecipients.into()));
    }
    let graph = account.provider == Provider::Microsoft && account.sign_in == SignIn::OAuth;
    let mut client = match sign_in(inner, account) {
        // Many Microsoft tenants have SMTP switched off. The same permission lets the message leave another way.
        Err(Error::SignIn(_) | Error::SignInAgain(_)) if graph => return copies.iter().try_for_each(|copy| send_through_graph(inner, account, &copy.named)),
        other => other?,
    };
    for (recipients, copy) in &ready {
        client.send(&draft.from.email, recipients, &copy.message)?;
    }
    client.quit();
    Ok(())
}

fn sign_in(inner: &Inner, account: &Account) -> Result<smtp::Client> {
    let mut again = false;
    loop {
        let secret = inner.keys.secret(account)?;
        let mut client = smtp::Client::connect(&account.smtp, &account.accepted)?;
        match client.sign_in(&account.smtp.user, &secret) {
            Ok(()) => return Ok(client),
            Err(Error::SignIn(_)) if matches!(secret, Secret::Token(_)) && !again => {
                again = true;
                inner.keys.forget_token(account);
            }
            Err(error) => return Err(error),
        }
    }
}

/// Microsoft Graph takes a whole MIME message and reads its recipients from the headers, the hidden ones too.
fn send_through_graph(inner: &Inner, account: &Account, message: &[u8]) -> Result<()> {
    use base64::Engine as _;
    let token = inner.keys.token(account, oauth::GRAPH_SEND)?;
    let body = base64::engine::general_purpose::STANDARD.encode(message);
    let (status, answer) = http::post("https://graph.microsoft.com/v1.0/me/sendMail", &token, "text/plain", body.as_bytes())?;
    match status {
        200..=299 => Ok(()),
        401 | 403 => Err(Error::SignInAgain(reason(&answer))),
        408 | 429 | 500..=599 => Err(Error::Offline(reason(&answer))),
        _ => Err(Error::Refused(reason(&answer))),
    }
}

fn reason(answer: &str) -> Said {
    let json: Option<serde_json::Value> = serde_json::from_str(answer).ok();
    json.and_then(|json| json["error"]["message"].as_str().map(str::to_string)).unwrap_or_else(|| answer.chars().take(200).collect()).into()
}
