//! Upstream main refresh for native writer admission.
use super::{exact_ref, Host, ORIGIN_MAIN};

const MAIN: &str = "refs/heads/main";
const MISSING: &str = "base_stale: no_origin_main";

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
            .is_ok_and(|remotes| !remotes.lines().any(|remote| remote == "origin"))
            || self
                .repo_listing(&["ls-remote", "--heads", "origin", MAIN])
                .is_ok_and(|refs| exact_ref(&refs, MAIN).is_none())
        {
            return Err(MISSING.into());
        }
        Err(fetch_error)
    }
}
