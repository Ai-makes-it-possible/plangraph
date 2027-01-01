//! Prove one positive branch update on the host-configured push endpoint.
use super::{
    expands,
    sessions::Sessions,
    target::{self, Push},
    Git,
};
use crate::push_grant::{valid_reference, valid_session, Authority, Error, Scope};
use pg_worker_core::routing_log;
use std::{path::Path, time::Instant};

struct Update {
    reference: String,
    source: String,
    remote: String,
}

/// Check only trusted event identity, a live grant, and one exact non-forced update.
pub(super) fn authorize(
    push: &Push<'_>,
    git: &Git,
    event_cwd: &Path,
    session: &str,
    authority: &dyn Fn() -> Result<Authority, Error>,
    sessions: &dyn Fn() -> Result<Sessions, Error>,
    deadline: Instant,
) -> Option<()> {
    if !valid_session(session) {
        return None;
    }
    let update = Update::resolve(push, git, deadline)?;
    let actual = git.cwd.as_deref()?;
    let root = target::root(actual, deadline)?;
    let sessions = sessions().ok()?;
    let binding = sessions.binding(session, event_cwd, &root)?;
    let authority = authority().ok()?;
    if !update.fast_forward(actual, &authority, deadline) {
        return None;
    }
    authority
        .check(
            Scope {
                reference: &update.reference,
                item: &binding.item,
                session,
            },
            deadline,
        )
        .ok()?;
    binding.live().then_some(())
}

impl Update {
    /// Resolve refspecs, the remote and Git push defaults only for a single provable branch.
    fn resolve(push: &Push<'_>, invocation: &Git, deadline: Instant) -> Option<Self> {
        if invocation.fed || invocation.moved || invocation.opaque || !push.scopable() {
            return None;
        }
        let cwd = invocation.cwd.as_deref()?;
        let branch = query(
            cwd,
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
            deadline,
        );
        let remote = target::remote(push, invocation, branch.as_deref());
        if remote.is_empty()
            || remote.starts_with('-')
            || expands(&remote)
            || target::mirrors(invocation, &remote)
        {
            return None;
        }
        let unsupported = [
            "push.followTags",
            "push.recurseSubmodules",
            "submodule.recurse",
        ];
        if unsupported.into_iter().any(|key| {
            target::setting(invocation, key).is_some_and(|value| {
                !matches!(
                    value.to_ascii_lowercase().as_str(),
                    "false" | "no" | "off" | "0" | "check"
                )
            })
        }) || target::setting(invocation, &format!("remote.{remote}.receivepack")).is_some()
        {
            return None;
        }
        let configured = target::settings(invocation, &format!("remote.{remote}.push"));
        let (source, dest) = match push.refspecs.as_slice() {
            [literal] => {
                let (source, dest) = refspec(literal)?;
                if dest.is_none() && !configured.is_empty() {
                    // Configured refspecs may remap a source-only operand.
                    let [mapping] = configured.as_slice() else {
                        return None;
                    };
                    let (mapped, dest) = refspec(mapping)?;
                    if branch_source(cwd, mapped, deadline)?
                        != branch_source(cwd, source, deadline)?
                    {
                        return None;
                    }
                    (source.to_owned(), Some(dest?.to_owned()))
                } else {
                    (source.to_owned(), dest.map(str::to_owned))
                }
            }
            [] => match configured.as_slice() {
                [literal] => {
                    let (source, dest) = refspec(literal)?;
                    (source.to_owned(), dest.map(str::to_owned))
                }
                [] => default_refspec(invocation, branch.as_deref()?, &remote)?,
                _ => return None,
            },
            _ => return None,
        };
        let reference = match dest {
            Some(dest) => dest,
            None => branch_source(cwd, &source, deadline)?,
        };
        if !valid_reference(&reference)
            || !target::protected(&reference)
            || query(cwd, &["check-ref-format", &reference], deadline).is_none()
        {
            return None;
        }
        Some(Self {
            reference,
            source,
            remote,
        })
    }

    /// Resolve the effective endpoint and prove that this update creates or fast-forwards the branch.
    fn fast_forward(&self, cwd: &Path, policy: &Authority, deadline: Instant) -> bool {
        let Some(expected) = policy.push_url.as_deref() else {
            return false;
        };
        let resolved = query(
            cwd,
            &["remote", "get-url", "--push", "--all", "--", &self.remote],
            deadline,
        );
        // A literal URL/path must already be the fixed endpoint, including Git URL rewrites.
        let endpoint = match resolved.as_deref() {
            Some(url) if url == expected => url,
            None if self.remote == expected => {
                let Some(url) = query(
                    cwd,
                    &["ls-remote", "--get-url", "--", &self.remote],
                    deadline,
                ) else {
                    return false;
                };
                let rewrites = target::effective_setting(
                    cwd,
                    &["--get-regexp", r"^url\..*\.pushinsteadof$"],
                    deadline,
                );
                if url != expected || rewrites.is_some() {
                    return false;
                }
                expected
            }
            _ => return false,
        };
        let rev = format!("{}^{{commit}}", self.source);
        let Some(local) = query(
            cwd,
            &["rev-parse", "--verify", "--end-of-options", &rev],
            deadline,
        )
        .filter(|oid| routing_log::full_oid(oid)) else {
            return false;
        };
        // An ambiguous symbolic source may name something other than the commit we proved.
        if !routing_log::full_oid(&self.source)
            && branch_source(cwd, &self.source, deadline).is_none()
        {
            return false;
        }
        match routing_log::remote_tip(endpoint, &self.reference, deadline) {
            Ok(None) => true,
            Ok(Some(tip)) => {
                let mut command = routing_log::command(cwd);
                command.args(["merge-base", "--is-ancestor", &tip, &local]);
                routing_log::capture(&mut command, deadline)
                    .is_ok_and(|result| result.status.success())
            }
            Err(_) => false,
        }
    }
}

/// Read a literal refspec without force, deletion, wildcards or an implicit namespace for a target.
fn refspec(spec: &str) -> Option<(&str, Option<&str>)> {
    if spec.is_empty() || spec.starts_with(['+', '-']) || expands(spec) || spec.contains('*') {
        return None;
    }
    match spec.split_once(':') {
        Some((source, dest)) if !source.is_empty() && valid_reference(dest) => {
            Some((source, Some(dest)))
        }
        Some(_) => None,
        None => Some((spec, None)),
    }
}

/// Resolve a source-only branch or HEAD without guessing at an ambiguous name.
fn branch_source(cwd: &Path, source: &str, deadline: Instant) -> Option<String> {
    let full = query(
        cwd,
        &[
            "rev-parse",
            "--symbolic-full-name",
            "--verify",
            "--end-of-options",
            source,
        ],
        deadline,
    )?;
    valid_reference(&full).then_some(full)
}

/// Resolve Git's branch-based defaults without matching or any implicit set of refs.
fn default_refspec(
    invocation: &Git,
    branch: &str,
    remote: &str,
) -> Option<(String, Option<String>)> {
    let current = format!("refs/heads/{branch}");
    let upstream_remote = target::setting(invocation, &format!("branch.{branch}.remote"));
    let upstream = || {
        let mut refs = target::settings(invocation, &format!("branch.{branch}.merge")).into_iter();
        let reference = refs.next()?;
        (refs.next().is_none() && upstream_remote.as_deref() == Some(remote)).then_some(reference)
    };
    let dest = match target::setting(invocation, "push.default").as_deref() {
        Some("current") => current.clone(),
        Some("upstream" | "tracking") => upstream()?,
        None | Some("simple") if upstream_remote.as_deref().unwrap_or("origin") != remote => {
            current.clone()
        }
        None | Some("simple")
            if upstream_remote.is_none()
                && target::setting(invocation, "push.autoSetupRemote").as_deref()
                    == Some("true") =>
        {
            current.clone()
        }
        None | Some("simple") => upstream().filter(|reference| reference == &current)?,
        _ => return None,
    };
    Some((current, Some(dest)))
}

/// Read the checkout with trusted Git and reject any diagnostic from an ambiguous resolution.
fn query(cwd: &Path, args: &[&str], deadline: Instant) -> Option<String> {
    let output = routing_log::capture(target::effective_git(cwd).args(args), deadline).ok()?;
    if !output.status.success() || !output.stderr.is_empty() {
        return None;
    }
    Some(
        String::from_utf8(output.stdout)
            .ok()?
            .trim_end_matches('\n')
            .to_owned(),
    )
}
