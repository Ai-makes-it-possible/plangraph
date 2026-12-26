//! What each login may do: the owner writes, a reader reads their projects and keeps a profile,
//! and every other login reads nothing and writes nothing.
use super::store::check_order;
use super::Config;
use std::collections::BTreeMap;

/// Who sends a request, decided once at the door.
pub(super) enum Who {
    Owner,
    /// A login with the projects given to it.
    Reader(Vec<String>),
    Other,
}

/// A login as the login proxy sends it.
fn is_login(login: &str) -> bool {
    !login.is_empty() && login.bytes().all(|b| b.is_ascii_graphic())
}

/// A reader's login also names a folder of the published data.
fn is_reader_login(login: &str) -> bool {
    (1..=64).contains(&login.len())
        && !login.starts_with('.')
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._@-".contains(&b))
}

/// The table `[readers]`, for the service and the publisher.
pub(crate) fn check_readers(readers: &BTreeMap<String, Vec<String>>) -> Result<(), &'static str> {
    let usable = |(login, projects): (&String, &Vec<String>)| {
        is_reader_login(login) && check_order(projects).is_ok()
    };
    match readers.iter().all(usable) {
        true => Ok(()),
        false => Err("readers"),
    }
}

/// An address that a browser may follow; `url` reads it by the rules of the page's `new URL`.
fn is_address(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://"))
        && url.bytes().all(|b| b.is_ascii_graphic())
        && url::Url::parse(url).is_ok()
}

impl Config {
    pub(super) fn who(&self, login: &str) -> Who {
        if login == self.owner_login {
            return Who::Owner;
        }
        match self.readers.get(login) {
            Some(projects) => Who::Reader(projects.clone()),
            None => Who::Other,
        }
    }

    /// The name of the first setting of the rights that is not usable.
    pub(super) fn check_rights(&self) -> Result<(), &'static str> {
        if !is_login(&self.owner_login) {
            return Err("owner_login");
        }
        if !self.sign_out_url.as_deref().is_none_or(is_address) {
            return Err("sign_out_url");
        }
        check_readers(&self.readers)?;
        // Also not in another case, which a login proxy may take for the same person.
        let taken = |login: &String| self.owner_login.eq_ignore_ascii_case(login);
        match self.readers.keys().any(taken) {
            true => Err("readers"),
            false => Ok(()),
        }
    }
}
