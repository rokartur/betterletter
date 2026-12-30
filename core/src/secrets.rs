//! Where passwords and tokens live: the system's keychain, never the database.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use crate::error::{Error, Reason, Result};

pub trait Secrets: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<String>>;
    fn set(&self, key: &str, value: &str) -> Result<()>;
    fn remove(&self, key: &str) -> Result<()>;
}

/// The login keychain, one item per account under the service `BetterLetter`.
#[cfg(target_os = "macos")]
pub struct Keychain;

#[cfg(any(target_os = "macos", target_os = "linux"))]
const SERVICE: &str = "BetterLetter";

/// `errSecItemNotFound`.
#[cfg(target_os = "macos")]
const NOT_FOUND: i32 = -25300;

#[cfg(target_os = "macos")]
impl Secrets for Keychain {
    fn get(&self, key: &str) -> Result<Option<String>> {
        match security_framework::passwords::get_generic_password(SERVICE, key) {
            Ok(bytes) => Ok(String::from_utf8(bytes).ok()),
            Err(error) if error.code() == NOT_FOUND => Ok(None),
            Err(error) => Err(Error::Store(Reason::Keychain(error.to_string()).into())),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        security_framework::passwords::set_generic_password(SERVICE, key, value.as_bytes()).map_err(|error| Error::Store(Reason::Keychain(error.to_string()).into()))
    }

    fn remove(&self, key: &str) -> Result<()> {
        match security_framework::passwords::delete_generic_password(SERVICE, key) {
            Err(error) if error.code() != NOT_FOUND => Err(Error::Store(Reason::Keychain(error.to_string()).into())),
            _ => Ok(()),
        }
    }
}

/// The Secret Service of the desktop (KWallet, GNOME Keyring, KeePassXC), one item per account under the service
/// `BetterLetter`. A locked one asks the user to open it, and each call waits for that, so none belongs on the UI's thread.
#[cfg(target_os = "linux")]
pub struct Keychain;

#[cfg(target_os = "linux")]
impl Keychain {
    fn with<T>(run: impl AsyncFnOnce(oo7::Keyring) -> oo7::Result<T>) -> Result<T> {
        async_io::block_on(async {
            let keyring = oo7::Keyring::host().await?;
            keyring.unlock().await?;
            run(keyring).await
        })
        .map_err(|error: oo7::Error| Error::Store(Reason::Keychain(error.to_string()).into()))
    }
}

#[cfg(target_os = "linux")]
impl Secrets for Keychain {
    fn get(&self, key: &str) -> Result<Option<String>> {
        Keychain::with(async |keyring| match keyring.search_items(&[("service", SERVICE), ("account", key)]).await?.first() {
            Some(item) => Ok(String::from_utf8(item.secret().await?.to_vec()).ok()),
            None => Ok(None),
        })
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        Keychain::with(async |keyring| keyring.create_item(&format!("{SERVICE}: {key}"), &[("service", SERVICE), ("account", key)], value, true).await)
    }

    fn remove(&self, key: &str) -> Result<()> {
        Keychain::with(async |keyring| keyring.delete(&[("service", SERVICE), ("account", key)]).await)
    }
}

/// Secrets that end with the process, for tests.
#[derive(Default)]
pub struct Memory(Mutex<HashMap<String, String>>);

impl Secrets for Memory {
    fn get(&self, key: &str) -> Result<Option<String>> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        self.0.lock().unwrap().insert(key.into(), value.into());
        Ok(())
    }

    fn remove(&self, key: &str) -> Result<()> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

/// A file only its owner can read: for systems without a keychain of their own and for a home given by `BETTERLETTER_HOME`,
/// where a development build would otherwise ask for the keychain after every compile.
pub struct File {
    path: PathBuf,
    lock: Mutex<()>,
}

impl File {
    pub fn new(path: PathBuf) -> File {
        File { path, lock: Mutex::new(()) }
    }

    fn read(&self) -> Result<HashMap<String, String>> {
        match std::fs::read(&self.path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(HashMap::new()),
            Err(error) => Err(Error::file(&self.path, error)),
        }
    }

    fn change(&self, change: impl FnOnce(&mut HashMap<String, String>)) -> Result<()> {
        use std::io::Write as _;
        let _guard = self.lock.lock().unwrap();
        let mut all = self.read()?;
        change(&mut all);
        let new = self.path.with_extension("new");
        let store = |error: std::io::Error| Error::file(&self.path, error);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(&new).and_then(|mut file| file.write_all(&serde_json::to_vec(&all).expect("a map of strings"))).map_err(store)?;
        std::fs::rename(&new, &self.path).map_err(store)
    }
}

impl Secrets for File {
    fn get(&self, key: &str) -> Result<Option<String>> {
        Ok(self.read()?.remove(key))
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        self.change(|all| {
            all.insert(key.into(), value.into());
        })
    }

    fn remove(&self, key: &str) -> Result<()> {
        self.change(|all| {
            all.remove(key);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs a Secret Service, so it runs only where asked to: on a bus of its own, never on the user's.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "writes to the keychain of the session it runs in"]
    fn the_keychain_keeps_replaces_and_forgets() {
        let key = "betterletter-test@example.com";
        assert_eq!(Keychain.get(key), Ok(None));
        Keychain.set(key, "first").unwrap();
        Keychain.set(key, "zażółć").unwrap();
        assert_eq!(Keychain.get(key), Ok(Some("zażółć".into())));
        Keychain.remove(key).unwrap();
        Keychain.remove(key).unwrap();
        assert_eq!(Keychain.get(key), Ok(None));
    }

    #[test]
    fn a_file_of_secrets_is_its_owners_alone() {
        let folder = std::env::temp_dir().join(format!("betterletter-secrets-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = File::new(folder.join("secrets.json"));
        assert_eq!(file.get("a"), Ok(None));
        file.set("a", "1").unwrap();
        file.set("b", "2").unwrap();
        file.remove("a").unwrap();
        assert_eq!((file.get("a"), file.get("b")), (Ok(None), Ok(Some("2".into()))));
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(folder.join("secrets.json")).unwrap().permissions()) & 0o777, 0o600);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
