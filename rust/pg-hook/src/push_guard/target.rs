//! Read what a push would update, and the hook setting it would run under.

use super::{expands, Git};
use pg_worker_core::git::git;
use std::path::Path;

/// Branch families whose pushes need the hook.
const PROTECTED: &[&str] = &["land/", "batch/", "lane/", "train/"];

/// The parts of one `git push` argument list.
#[derive(Default)]
pub(super) struct Push<'a> {
    pub no_verify: bool,
    /// `-n`, which skips no hook but is refused with the hook-skipping spellings.
    pub dry_short: bool,
    every: bool,
    tags: bool,
    repository: Option<&'a str>,
    refspecs: Vec<&'a str>,
}

impl<'a> Push<'a> {
    /// Separate options, the repository and the refspecs.
    pub fn read(args: &'a [String]) -> Self {
        let mut push = Push::default();
        let mut words = args.iter().map(String::as_str);
        let (mut positionals, mut options) = (Vec::new(), true);
        while let Some(word) = words.next() {
            if !options || !word.starts_with('-') || word == "-" {
                positionals.push(word);
            } else if word == "--" {
                options = false;
            } else if word.starts_with("--no-veri") && "--no-verify".starts_with(word) {
                push.no_verify = true;
            } else if matches!(word, "--all" | "--mirror" | "--branches") {
                push.every = true;
            } else if word == "--tags" {
                push.tags = true;
            } else if let Some(value) = word.strip_prefix("--repo=") {
                push.repository = Some(value);
            } else if word == "--repo" {
                push.repository = words.next();
            } else if matches!(
                word,
                "--push-option" | "--receive-pack" | "--exec" | "--recurse-submodules"
            ) {
                words.next();
            } else if !word.starts_with("--") {
                let cluster = &word[1..];
                let flags = cluster.split('o').next().unwrap_or_default();
                push.dry_short |= flags.contains('n');
                if cluster.ends_with('o') && flags.len() + 1 == cluster.len() {
                    words.next();
                }
            }
        }
        let mut positionals = positionals.into_iter();
        push.repository = positionals.next().or(push.repository);
        push.refspecs = positionals.collect();
        push
    }
}

/// The last value of a setting, from the command line first.
pub(super) fn setting(command: &Git, key: &str) -> Option<String> {
    let folded = key.to_ascii_lowercase();
    if let Some((_, value)) = command.inline.iter().rev().find(|(k, _)| *k == folded) {
        return Some(value.clone());
    }
    let cwd = command.cwd.as_deref().unwrap_or(Path::new("."));
    git(cwd, &["config", "--get", key]).ok()
}

/// Every value of a repeatable setting.
fn settings(command: &Git, key: &str) -> Vec<String> {
    let cwd = command.cwd.as_deref().unwrap_or(Path::new("."));
    let stored = git(cwd, &["config", "--get-all", key]).unwrap_or_default();
    let folded = key.to_ascii_lowercase();
    let inline = command.inline.iter().filter(|(k, _)| *k == folded);
    stored
        .lines()
        .map(str::to_owned)
        .chain(inline.map(|(_, value)| value.clone()))
        .collect()
}

/// Whether the configured hook folder is no folder at all.
pub(super) fn hooks_disabled(command: &Git) -> bool {
    let Some(cwd) = command.cwd.as_deref() else {
        return false;
    };
    let Ok(value) = git(cwd, &["config", "--get", "--type=path", "core.hooksPath"]) else {
        return false;
    };
    let root = git(cwd, &["rev-parse", "--show-toplevel"]).ok();
    let base = root.as_deref().map_or(cwd, Path::new);
    value.is_empty() || !base.join(&value).is_dir()
}

/// Whether every branch this push would update is known and unprotected.
pub(super) fn unprotected(push: &Push<'_>, command: &Git) -> bool {
    if command.fed || push.every {
        return false;
    }
    let branches = match push.refspecs.is_empty() {
        true if push.tags => Some(Vec::new()),
        true => defaults(push, command),
        false => destinations(&push.refspecs, command),
    };
    branches.is_some_and(|branches| {
        branches.iter().all(|branch| {
            let name = branch.strip_prefix("refs/").unwrap_or(branch);
            let name = name.strip_prefix("heads/").unwrap_or(name);
            !PROTECTED.iter().any(|family| name.starts_with(family))
        })
    })
}

/// The checked-out branch, `None` when detached or unreadable.
fn current(command: &Git) -> Option<String> {
    let cwd = command.cwd.as_deref()?;
    git(cwd, &["symbolic-ref", "--quiet", "--short", "HEAD"]).ok()
}

/// The remote names of explicit refspecs, `None` when one cannot be read.
fn destinations(refspecs: &[&str], command: &Git) -> Option<Vec<String>> {
    let mut found = Vec::new();
    let mut words = refspecs.iter();
    while let Some(&word) = words.next() {
        if word == "tag" {
            words.next();
            continue;
        }
        let spec = word.strip_prefix('+').unwrap_or(word);
        let name = spec.rsplit(':').next().unwrap_or(spec);
        if name.is_empty() || name.contains('*') || expands(spec) {
            return None;
        }
        found.push(match name {
            "HEAD" | "@" => current(command)?,
            _ => name.to_owned(),
        });
    }
    Some(found)
}

/// What a push without refspecs updates under the repository's settings.
fn defaults(push: &Push<'_>, command: &Git) -> Option<Vec<String>> {
    command.cwd.as_deref()?;
    let branch = current(command)?;
    let remote = push
        .repository
        .map(str::to_owned)
        .or_else(|| setting(command, &format!("branch.{branch}.pushRemote")))
        .or_else(|| setting(command, "remote.pushDefault"))
        .or_else(|| setting(command, &format!("branch.{branch}.remote")))
        .unwrap_or_else(|| "origin".into());
    if expands(&remote)
        || setting(command, &format!("remote.{remote}.mirror")).as_deref() == Some("true")
    {
        return None;
    }
    let configured = settings(command, &format!("remote.{remote}.push"));
    if !configured.is_empty() {
        let refspecs: Vec<&str> = configured.iter().map(String::as_str).collect();
        return destinations(&refspecs, command);
    }
    match setting(command, "push.default").as_deref() {
        Some("matching") => None,
        Some("nothing") => Some(Vec::new()),
        Some("upstream" | "tracking") => {
            Some(vec![
                setting(command, &format!("branch.{branch}.merge")).unwrap_or(branch)
            ])
        }
        _ => Some(vec![branch]),
    }
}
