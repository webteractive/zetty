//! This server's agent accounts, saved in `accounts.json` beside the
//! workspace with the same crash-safe writes.

use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use zetty_model::accounts::Account;
use zetty_model::agents::Harness;
use zetty_proto::{ErrorCode, Msg};

use crate::durable;

pub struct AccountStore {
    list: Mutex<Vec<Account>>,
    file: PathBuf,
}

fn error(code: ErrorCode, message: impl Into<String>) -> Msg {
    Msg::Error {
        code,
        message: message.into(),
    }
}

impl AccountStore {
    /// Reads the saved accounts. A file that does not parse is moved aside
    /// (the logins themselves live in their config folders, untouched); one
    /// that cannot be read stops the server.
    pub fn load(file: PathBuf) -> io::Result<AccountStore> {
        let parse = |b: &[u8]| serde_json::from_slice::<Vec<Account>>(b).ok();
        let list = match durable::read_with_fallback(&file, parse) {
            Ok(Some((list, durable::Source::Backup))) => {
                // Before the next save makes it the backup.
                let _ = durable::set_aside(&file);
                eprintln!(
                    "zettyd: {} was unreadable; using its backup",
                    file.display()
                );
                list
            }
            Ok(found) => found.map(|(l, _)| l).unwrap_or_default(),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                let mut aside = file.clone().into_os_string();
                aside.push(".corrupt");
                let _ = std::fs::rename(&file, aside);
                eprintln!("zettyd: {} was unreadable; moved aside", file.display());
                Vec::new()
            }
            Err(e) => return Err(e),
        };
        Ok(AccountStore {
            list: Mutex::new(list),
            file,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Account>> {
        self.list.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn all(&self) -> Vec<Account> {
        self.lock().clone()
    }

    pub fn get(&self, id: &str) -> Option<Account> {
        self.lock().iter().find(|a| a.id == id).cloned()
    }

    pub fn msg(&self) -> Msg {
        Msg::Accounts {
            accounts: serde_json::to_value(&*self.lock()).unwrap_or_default(),
        }
    }

    fn save(&self, list: &[Account]) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(list).map_err(io::Error::other)?;
        durable::write(&self.file, &bytes)
    }

    pub fn add(&self, harness: &str, name: &str, config_dir: &str) -> Msg {
        let account = match Account::new(Harness::from(harness.to_owned()), name, config_dir) {
            Ok(a) => a,
            Err(e) => return error(ErrorCode::Unsupported, e),
        };
        let mut list = self.lock();
        if list
            .iter()
            .any(|a| a.harness == account.harness && a.config_dir == account.config_dir)
        {
            return error(
                ErrorCode::Exists,
                format!("an account already uses {}", account.config_dir),
            );
        }
        let mut next = list.clone();
        next.push(account);
        if let Err(e) = self.save(&next) {
            return error(
                ErrorCode::Internal,
                format!("could not save the accounts: {e}"),
            );
        }
        *list = next;
        drop(list);
        self.msg()
    }

    /// Removes an account no pane uses (`in_use` says whether one does).
    pub fn remove(&self, id: &str, in_use: bool) -> Msg {
        if in_use {
            return error(
                ErrorCode::Exists,
                format!("a pane still runs under account {id}"),
            );
        }
        let mut list = self.lock();
        if !list.iter().any(|a| a.id == id) {
            return error(ErrorCode::NotFound, format!("no account {id}"));
        }
        let next: Vec<Account> = list.iter().filter(|a| a.id != id).cloned().collect();
        if let Err(e) = self.save(&next) {
            return error(
                ErrorCode::Internal,
                format!("could not save the accounts: {e}"),
            );
        }
        *list = next;
        drop(list);
        self.msg()
    }
}
