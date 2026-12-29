//! What each connection signs in with. Passwords and refresh tokens stay in the keychain; access tokens live an hour in
//! memory, shared by the connections of an account.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use crate::error::{Error, Reason, Result};
use crate::imap::Secret;
use crate::model::Account;
use crate::oauth::{self, App, Tokens};
use crate::provider::{Provider, SignIn};
use crate::secrets::Secrets;

/// The client IDs this app is registered under, where it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Apps {
    pub google: Option<App>,
    pub microsoft: Option<App>,
}

impl Apps {
    pub fn of(&self, provider: Provider) -> Option<&App> {
        match provider {
            Provider::Google => self.google.as_ref(),
            Provider::Microsoft => self.microsoft.as_ref(),
            _ => None,
        }
        .filter(|app| !app.id.trim().is_empty())
    }
}

/// Access tokens by address and scope, with the second they end.
type Fresh = HashMap<(String, &'static str), (String, i64)>;

pub(super) struct Keys {
    secrets: Arc<dyn Secrets>,
    pub apps: RwLock<Apps>,
    /// Held while a token is refreshed: Microsoft's refresh tokens change each time, so two refreshes at once lose one.
    fresh: Mutex<Fresh>,
}

impl Keys {
    pub fn new(secrets: Arc<dyn Secrets>, apps: Apps) -> Keys {
        Keys { secrets, apps: RwLock::new(apps), fresh: Mutex::default() }
    }

    pub fn secret(&self, account: &Account) -> Result<Secret> {
        match account.sign_in {
            SignIn::Password => Ok(Secret::Password(self.kept(account)?)),
            SignIn::OAuth => Ok(Secret::Token(self.token(account, "")?)),
        }
    }

    fn kept(&self, account: &Account) -> Result<String> {
        self.secrets.get(&name(&account.email))?.ok_or_else(|| Error::SignInAgain(Reason::NothingKept.into()))
    }

    /// An access token for `scope`; `""` stands for the mail connections.
    pub fn token(&self, account: &Account, scope: &'static str) -> Result<String> {
        let mut fresh = self.fresh.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let key = (name(&account.email), scope);
        if let Some((token, _)) = fresh.get(&key).filter(|(_, expires)| *expires > oauth::now()) {
            return Ok(token.clone());
        }
        let app = self.apps.read().unwrap().of(account.provider).cloned().ok_or_else(|| Error::SignInAgain(Reason::NoClient.into()))?;
        let tokens = oauth::refresh(account.provider, &app, &self.kept(account)?, Some(scope).filter(|scope| !scope.is_empty()))?;
        if let Some(refresh) = &tokens.refresh {
            self.secrets.set(&key.0, refresh)?;
        }
        fresh.insert(key, (tokens.access.clone(), tokens.expires));
        Ok(tokens.access)
    }

    /// The server did not take the token; the next one is a new one.
    pub fn forget_token(&self, account: &Account) {
        let email = name(&account.email);
        self.fresh.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).retain(|(own, _), _| *own != email);
    }

    pub fn keep(&self, email: &str, secret: &Kept) -> Result<()> {
        let key = name(email);
        match secret {
            Kept::Password(password) => self.secrets.set(&key, password),
            Kept::Tokens(tokens) => {
                let refresh = tokens.refresh.as_ref().ok_or_else(|| Error::SignInAgain(Reason::NoPermission.into()))?;
                self.secrets.set(&key, refresh)?;
                self.fresh.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert((key, ""), (tokens.access.clone(), tokens.expires));
                Ok(())
            }
        }
    }

    pub fn remove(&self, email: &str) -> Result<()> {
        self.secrets.remove(&name(email))
    }
}

/// What a sign-in leaves behind for the next one.
#[derive(Clone, PartialEq, Eq)]
pub enum Kept {
    Password(String),
    Tokens(Tokens),
}

impl Kept {
    pub fn secret(&self) -> Secret {
        match self {
            Kept::Password(password) => Secret::Password(password.clone()),
            Kept::Tokens(tokens) => Secret::Token(tokens.access.clone()),
        }
    }
}

fn name(email: &str) -> String {
    email.to_lowercase()
}
