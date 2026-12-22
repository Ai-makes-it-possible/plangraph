//! Durable evidence for publication on the owning host.
use super::*;
use sha2::{Digest, Sha256};

/// The native Git runner observed a failed pre-push hook before any ref update.
pub const LOCAL_HOOK_DECLINED: &str = "pre-push hook declined before sending refs:\n";
/// The owning adapter failed to prepare or spawn Git, so no ref update was sent.
pub const PUSH_NOT_STARTED: &str = "git push did not start:\n";

#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Pending {
    head: String,
    target: String,
    endpoint: String,
    stamp: String,
    desired: RemoteRefs,
    previous: RemoteRefs,
    entered_git: bool,
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Bind the local green stamp contents of the exact head.
fn green_digest(repo: &Path, head: &str) -> Result<String, String> {
    let path = fast_check_stamp(repo, head).map_err(|error| error.to_string())?;
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("no green stamp for {head}: {error}"))?;
    if !text_is_green(&text, head) {
        return Err(format!("no green stamp for {head}"));
    }
    super::super::bound_tree(repo, head, &text)?;
    Ok(digest(text.as_bytes()))
}

impl Pending {
    /// Capture a fresh publication before Cargo preflight or push hooks.
    pub fn bind(
        repo: &Path,
        head: &str,
        target: &str,
        run: impl FnMut(&[&str]) -> Result<String, String>,
    ) -> Result<Self, String> {
        Self::bind_inner(repo, head, target, true, run)
    }

    /// Bind a quota-stop handoff. A lane still requires its exact green receipt.
    pub fn bind_quota(
        repo: &Path,
        head: &str,
        target: &str,
        run: impl FnMut(&[&str]) -> Result<String, String>,
    ) -> Result<Self, String> {
        Self::bind_inner(repo, head, target, false, run)
    }

    /// Distinguish accepted publication evidence from an unstamped quota-stop handoff.
    pub fn has_stamp_binding(&self) -> bool {
        !self.stamp.is_empty()
    }

    /// Pin endpoint, exact old and desired refs, and the stamp when required by the caller or lane.
    fn bind_inner(
        repo: &Path,
        head: &str,
        target: &str,
        require_stamp: bool,
        mut run: impl FnMut(&[&str]) -> Result<String, String>,
    ) -> Result<Self, String> {
        let target = branch_ref(target);
        if !target.starts_with("refs/heads/") || !full_oid(head) {
            return Err("managed publication requires a full head and branch ref".into());
        }
        git(repo, &["check-ref-format", &target]).map_err(|error| error.to_string())?;
        require_object_type(repo, head, "commit")?;
        let designated = is_lane_target(&target).then(|| receipt_ref_for(&target));
        let stamp = if require_stamp || designated.is_some() {
            green_digest(repo, head)?
        } else {
            String::new()
        };
        let receipt = if designated.is_some() {
            local_green_receipt(repo, head)?
        } else {
            String::new()
        };
        let endpoint = push_endpoint(&mut run)?;
        let previous = RemoteRefs::read(&endpoint, &target, designated.as_deref(), &mut run)?;
        Ok(Self {
            head: head.into(),
            target,
            endpoint: digest(endpoint.as_bytes()),
            stamp,
            previous,
            desired: RemoteRefs {
                tip: head.into(),
                receipt,
            },
            entered_git: false,
        })
    }

    /// Verify the current authority and read both sides of a lane update together.
    fn observe(
        &self,
        repo: &Path,
        head: &str,
        target: &str,
        run: &mut impl FnMut(&[&str]) -> Result<String, String>,
    ) -> Result<RemoteRefs, String> {
        if self.head != head
            || self.target != branch_ref(target)
            || self.desired.tip != head
            || (self.has_stamp_binding() && self.stamp != green_digest(repo, head)?)
        {
            return Err(
                "publication head, destination or green stamp differs from the saved intent".into(),
            );
        }
        let designated = is_lane_target(&self.target).then(|| receipt_ref_for(&self.target));
        if designated.is_some() && self.desired.receipt != local_green_receipt(repo, head)? {
            return Err("publication receipt differs from the saved intent".into());
        }
        let endpoint = push_endpoint(run)?;
        if digest(endpoint.as_bytes()) != self.endpoint {
            return Err("origin push destination differs from the saved intent".into());
        }
        RemoteRefs::read(&endpoint, &self.target, designated.as_deref(), run)
    }

    /// Settle a verified effect or run the one fast-forward push from its original baseline.
    pub fn publish(
        &mut self,
        repo: &Path,
        head: &str,
        target: &str,
        mut run: impl FnMut(&[&str]) -> Result<String, String>,
        preflight: impl FnOnce() -> Result<(), String>,
        mut save: impl FnMut(&Self) -> Result<(), String>,
    ) -> Result<(), String> {
        let before = self.observe(repo, head, target, &mut run).map_err(park)?;
        if before == self.desired {
            return Ok(());
        }
        if self.entered_git
            || before != self.previous
            || before.tip == head
            || (before.tip.is_empty() && !before.receipt.is_empty())
        {
            return Err(
                "publication pending: the effect is uncertain at the saved destination".into(),
            );
        }
        if !before.tip.is_empty() {
            git(
                repo,
                &[
                    "--no-replace-objects",
                    "merge-base",
                    "--is-ancestor",
                    &before.tip,
                    head,
                ],
            )
            .map_err(|_| park("publication would not fast-forward the saved destination"))?;
        }
        preflight()?;
        if self.observe(repo, head, target, &mut run).map_err(park)? != before {
            return Err("publication pending: remote refs changed during Cargo preflight".into());
        }
        self.entered_git = true;
        save(self).map_err(park)?;
        let lease = format!("--force-with-lease={}:{}", self.target, self.previous.tip);
        let update = format!("{head}:{}", self.target);
        let push = if is_lane_target(&self.target) {
            push_pair(
                &update,
                &receipt_ref_for(&self.target),
                &self.desired.receipt,
                &self.previous.receipt,
                Some(&lease),
                &mut run,
            )
        } else {
            run(&[
                "--no-replace-objects",
                "push",
                "--no-follow-tags",
                &lease,
                "origin",
                &update,
            ])
            .map(|_| ())
        };
        let unsent = push.as_ref().is_err_and(|error| {
            error.starts_with(LOCAL_HOOK_DECLINED) || error.starts_with(PUSH_NOT_STARTED)
        });
        if unsent {
            self.entered_git = false;
            save(self).map_err(park)?;
        }
        match self.observe(repo, head, target, &mut run) {
            Ok(after) if after == self.desired => Ok(()),
            Ok(after) if after == before && unsent => push,
            _ => Err(push.err().map_or_else(
                || "publication pending: remote refs did not confirm the push".into(),
                |error| format!("publication pending: {error}"),
            )),
        }
    }
}

/// Keep the owning writer's saved intent when publication authority cannot be verified.
fn park(error: impl std::fmt::Display) -> String {
    format!("publication pending: {error}")
}
