//! Prove a hook bypass names one positive branch update before looking up a grant.

use super::{expands, target, Git, Push};
use pg_worker_core::git::git;
use std::path::PathBuf;

/// Resolve one literal non-forced branch update. An unresolved push has no grant scope.
pub(super) fn scope(push: &Push<'_>, command: &Git) -> Option<(String, PathBuf)> {
    if command.fed || !command.inline.is_empty() || push.unscoped() {
        return None;
    }
    let cwd = command.cwd.as_deref()?;
    let branch = target::current(command);
    let remote = target::remote(push, command, branch.as_deref());
    if expands(&remote)
        || target::mirrors(command, &remote)
        || target::setting(command, "push.followTags").is_some_and(|value| {
            !matches!(
                value.to_ascii_lowercase().as_str(),
                "" | "false" | "no" | "off" | "0"
            )
        })
        || target::setting(command, "push.recurseSubmodules").is_some_and(|value| {
            !matches!(
                value.to_ascii_lowercase().as_str(),
                "" | "no" | "false" | "off" | "0"
            )
        })
    {
        return None;
    }
    let configured = target::settings(command, &format!("remote.{remote}.push"));
    let reference = match push.refspecs() {
        [spec] if spec.contains(':') => destination(spec)?,
        [spec] => {
            if spec.starts_with('+') || expands(spec) || *spec == "tag" {
                return None;
            }
            let source = git(
                cwd,
                &[
                    "rev-parse",
                    "--verify",
                    "--symbolic-full-name",
                    "--end-of-options",
                    spec,
                ],
            )
            .ok()?;
            if matches!(
                target::setting(command, "push.default").as_deref(),
                Some("upstream" | "tracking")
            ) {
                let name = source.strip_prefix("refs/heads/")?;
                if target::setting(command, &format!("branch.{name}.merge"))
                    .is_some_and(|upstream| upstream != source)
                {
                    return None;
                }
            }
            if configured.is_empty() {
                source
            } else {
                // Only a single configured mapping to the same ref is unambiguous here.
                let [mapped] = configured.as_slice() else {
                    return None;
                };
                (destination(mapped)? == source).then_some(source)?
            }
        }
        [] => match configured.as_slice() {
            [spec] => destination(spec)?,
            [] => {
                let branch = branch?;
                match target::setting(command, "push.default").as_deref() {
                    Some("upstream" | "tracking") => {
                        target::setting(command, &format!("branch.{branch}.merge"))?
                    }
                    None | Some("simple" | "current") => format!("refs/heads/{branch}"),
                    _ => return None,
                }
            }
            _ => return None,
        },
        _ => return None,
    };
    if !reference.starts_with("refs/heads/") || git(cwd, &["check-ref-format", &reference]).is_err()
    {
        return None;
    }
    let workspace = git(cwd, &["rev-parse", "--show-toplevel"]).ok()?;
    Some((reference, workspace.into()))
}

/// Read a literal full branch destination paired with a positive source.
fn destination(spec: &str) -> Option<String> {
    let (source, destination) = spec.split_once(':')?;
    if source.is_empty() || source.starts_with('+') || spec.contains('*') || expands(spec) {
        return None;
    }
    Some(destination.to_owned())
}
