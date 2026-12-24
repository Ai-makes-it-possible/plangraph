//! What each login may do, from `owner-web.toml`: the owner writes, the test login saves for
//! its one item, every other login reads nothing and writes nothing.
use super::store::is_item_name;
use super::Config;

/// Who sends a request, decided once at the door.
pub(super) enum Who {
    Owner,
    /// The test login with the one item it saves for.
    Test(String),
    Other,
}

/// A login as the login proxy sends it.
fn is_login(login: &str) -> bool {
    !login.is_empty() && login.bytes().all(|b| b.is_ascii_graphic())
}

impl Config {
    pub(super) fn who(&self, login: &str) -> Who {
        if login == self.owner_login {
            return Who::Owner;
        }
        match (&self.test_login, &self.test_key) {
            (Some(test), Some(key)) if test == login => Who::Test(key.clone()),
            _ => Who::Other,
        }
    }

    /// The name of the first setting of the rights that is not usable.
    pub(super) fn check_rights(&self) -> Result<(), &'static str> {
        if !is_login(&self.owner_login) {
            return Err("owner_login");
        }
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
