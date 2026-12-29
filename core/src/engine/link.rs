//! What the app holds of a running account: a way to give its thread work, to read its state and to cut it off.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, mpsc};
use std::time::Duration;

use super::worker::Command;
use super::{Event, Inner, Status};
use crate::error::{Error, Result};
use crate::imap::{Client, Secret};
use crate::model::{Account, AccountId};
use crate::net::Closer;

/// The two connections of an account.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Line {
    /// Fetches and changes.
    Work = 0,
    /// Waits for new mail.
    Watch = 1,
}

pub(super) struct Link {
    pub account: AccountId,
    commands: mpsc::Sender<Command>,
    stopped: AtomicBool,
    /// The watching connection is up, so asking for new mail every few minutes is enough.
    pub watching: AtomicBool,
    closers: Mutex<[Option<Closer>; 2]>,
    status: Mutex<Status>,
    /// Counts the reasons to stop pausing.
    turns: Mutex<u64>,
    turned: Condvar,
}

impl Link {
    pub fn new(account: AccountId, commands: mpsc::Sender<Command>) -> Link {
        Link {
            account,
            commands,
            stopped: AtomicBool::new(false),
            watching: AtomicBool::new(false),
            closers: Mutex::default(),
            status: Mutex::default(),
            turns: Mutex::default(),
            turned: Condvar::new(),
        }
    }

    pub fn tell(&self, command: Command) {
        // The thread is gone only when the account is.
        let _ = self.commands.send(command);
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    pub fn set_status(&self, inner: &Inner, status: Status) {
        let mut own = self.status.lock().unwrap();
        if *own != status {
            *own = status;
            drop(own);
            inner.emit(Event::Status(self.account));
        }
    }

    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    /// Ends both threads of the account wherever they are.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
        self.hang_up(Line::Work);
        self.hang_up(Line::Watch);
        self.tell(Command::Stop);
        self.wake();
    }

    fn hold(&self, line: Line, closer: Closer) {
        self.closers.lock().unwrap()[line as usize] = Some(closer);
        // Stopped while the connection was being made: `stop` could not see it.
        if self.stopped() {
            self.hang_up(line);
        }
    }

    /// Closes a connection from outside; its thread then notices and makes a new one.
    pub fn hang_up(&self, line: Line) {
        if let Some(closer) = self.closers.lock().unwrap()[line as usize].take() {
            closer.close();
        }
    }

    pub fn wake(&self) {
        *self.turns.lock().unwrap() += 1;
        self.turned.notify_all();
    }

    /// Waits until the time is over or someone calls `wake`.
    pub fn pause(&self, time: Duration) {
        let turns = self.turns.lock().unwrap();
        let before = *turns;
        let _ = self.turned.wait_timeout_while(turns, time, |turns| *turns == before && !self.stopped());
    }
}

/// How long to leave a server alone after `failures` in a row.
pub(super) fn backoff(failures: u32) -> Duration {
    Duration::from_secs([3, 10, 30, 60, 120, 300][(failures.max(1) as usize - 1).min(5)])
}

/// A signed-in connection for an account.
pub(super) fn connect(inner: &Inner, account: &Account, link: &Link, line: Line) -> Result<Client> {
    let mut again = false;
    loop {
        if link.stopped() {
            return Err(Error::Offline("closed".into()));
        }
        inner.online()?;
        let secret = inner.keys.secret(account)?;
        let mut client = Client::connect(&account.imap, &account.accepted)?;
        link.hold(line, client.closer()?);
        // The user may have gone offline while the connection was being made.
        inner.online()?;
        match client.sign_in(&account.imap.user, &secret) {
            Ok(()) => return Ok(client),
            // A token can end before its time, as after a change of the password. A new one tells.
            Err(Error::SignIn(_)) if matches!(secret, Secret::Token(_)) && !again => {
                again = true;
                inner.keys.forget_token(account);
            }
            Err(Error::SignIn(text)) if matches!(secret, Secret::Token(_)) => return Err(Error::SignInAgain(text)),
            Err(error) => return Err(error),
        }
    }
}
