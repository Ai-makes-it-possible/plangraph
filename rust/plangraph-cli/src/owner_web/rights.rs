//! What each login may do, from `owner-web.toml`: the owner writes, the test login saves for
//! its one item, a reader reads the projects given to them and keeps a profile, every other
//! login reads nothing and writes nothing.
use super::store::{check_order, is_item_name};
use super::Config;
use std::collections::BTreeMap;

/// Who sends a request, decided once at the door.
pub(super) enum Who {
    Owner,
    /// The test login with the one item it saves for.
    Test(String),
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
        match (&self.test_login, &self.test_key) {
            (Some(test), Some(key)) if test == login => Who::Test(key.clone()),
            _ => match self.readers.get(login) {
                Some(projects) => Who::Reader(projects.clone()),
                None => Who::Other,
            },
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
        self.check_test_login()?;
        check_readers(&self.readers)?;
        // Also not in another case, which a login proxy may take for the same person.
        let taken = |login: &String| {
            let others = [Some(&self.owner_login), self.test_login.as_ref()];
            let mut others = others.into_iter().flatten();
            others.any(|other| other.eq_ignore_ascii_case(login))
        };
        match self.readers.keys().any(taken) {
            true => Err("readers"),
            false => Ok(()),
        }
    }

    fn check_test_login(&self) -> Result<(), &'static str> {
        match (&self.test_login, &self.test_key) {
            (None, None) => Ok(()),
            // Also not the owner's name in another case, which a login proxy may take for it.
            (Some(test), Some(_))
                if !is_login(test) || test.eq_ignore_ascii_case(&self.owner_login) =>
            {
                Err("test_login")
            }
            (Some(_), Some(key)) if !is_item_name(key) => Err("test_key"),
            (Some(_), Some(_)) => Ok(()),
            (Some(_), None) => Err("test_key"),
            (None, Some(_)) => Err("test_login"),
        }
    }
}
