//! Upstream main refresh for native writer admission.
use super::{exact_ref, Host, ORIGIN_MAIN};
use crate::base_admission::{lacks_origin, MISSING_MAIN};

const MAIN: &str = "refs/heads/main";

impl Host {
    /// Refresh origin/main or distinguish an absent upstream from a failed fetch.
    pub(super) fn refresh_main(&self) -> Result<(), String> {
        let refspec = format!("+{MAIN}:{ORIGIN_MAIN}");
        let Err(fetch_error) =
            self.repo_git(&["fetch", "--no-write-fetch-head", "origin", &refspec])
        else {
            return Ok(());
        };
        if self
            .repo_git(&["remote"])
            .is_ok_and(|remotes| lacks_origin(&remotes))
            || self
                .repo_listing(&["ls-remote", "--heads", "origin", MAIN])
                .is_ok_and(|refs| exact_ref(&refs, MAIN).is_none())
        {
            return Err(MISSING_MAIN.into());
        }
        Err(fetch_error)
    }
}
