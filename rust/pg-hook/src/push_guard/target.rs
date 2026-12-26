//! Read what a push would update, and the hook setting it would run under.

use super::{expands, Git};
use pg_worker_core::git::git;
use std::path::Path;

/// Branch families subject to additional dry-run screening.
const SCREEN_DRY_RUN: &[&str] = &["land/", "batch/", "lane/", "train/", "codex/batch-"];

/// The parts of one `git push` argument list.
#[derive(Default)]
pub(super) struct Push<'a> {
    pub no_verify: bool,
    /// `-n` or `--dry-run`, which skips no hook and is screened like a push that does.
    pub dry_run: bool,
    every: bool,
    tags: bool,
    unscoped: bool,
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
            } else if word.starts_with("--") {
                push.long(word, &mut words);
            } else {
                let cluster = &word[1..];
                let flags = cluster.split('o').next().unwrap_or_default();
                push.dry_run |= flags.contains('n');
                push.unscoped |=
                    cluster.contains('o') || flags.bytes().any(|b| !b"nqvu".contains(&b));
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

    /// Whether this push can update additional refs or request a forced update.
    pub(super) fn unscoped(&self) -> bool {
        self.unscoped || self.every || self.tags
    }

    /// The refspec operands, after option arguments and the repository.
    pub(super) fn refspecs(&self) -> &[&str] {
        &self.refspecs
    }

    /// Read one long option. Git takes any unambiguous beginning of a name and stops on an
    /// ambiguous one, so every beginning can be read as the option it starts.
    fn long(&mut self, word: &'a str, words: &mut impl Iterator<Item = &'a str>) {
        let (name, value) = match word.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (word, None),
        };
        let is = |full: &str| full.starts_with(name);
        if is("--dry-run") {
            self.dry_run = true;
        } else if is("--all") || is("--mirror") || is("--branches") {
            self.every = true;
        } else if is("--tags") {
            self.tags = true;
        } else if is("--no-tags") {
            self.tags = false;
        } else if is("--repo") {
            self.repository = value.or_else(|| words.next());
            self.unscoped = true;
        } else if ![
            "--atomic",
            "--porcelain",
            "--progress",
            "--quiet",
            "--set-upstream",
            "--verbose",
        ]
        .into_iter()
        .any(|option| option == name)
        {
            self.unscoped = true;
            if value.is_none()
                && [
                    "--push-option",
                    "--receive-pack",
                    "--exec",
                    "--recurse-submodules",
                ]
                .into_iter()
                .any(is)
            {
                words.next();
            }
        }
    }
}

/// The last value of a setting, from the command line first.
pub(super) fn setting(command: &Git, key: &str) -> Option<String> {
    let folded = key.to_ascii_lowercase();
    if let Some((_, value)) = command.inline.iter().rev().find(|(k, _)| *k == folded) {
        return Some(value.clone());
    }
    git(command.cwd.as_deref()?, &["config", "--get", key]).ok()
}

/// Whether Git runs `name` itself, so that no alias of any repository stands in for it.
pub(super) fn is_command(name: &str) -> bool {
    git(Path::new("."), &["--list-cmds=builtins,main,others"])
        .is_ok_and(|list| list.lines().any(|line| line == name))
}

/// Whether the remote mirrors every ref, in any of Git's spellings of true.
pub(super) fn mirrors(command: &Git, remote: &str) -> bool {
    let key = format!("remote.{remote}.mirror");
    let folded = key.to_ascii_lowercase();
    if let Some((_, value)) = command.inline.iter().rev().find(|(k, _)| *k == folded) {
        let value = value.to_ascii_lowercase();
        return !matches!(value.as_str(), "false" | "no" | "off" | "0" | "");
    }
    command.cwd.as_deref().is_some_and(|cwd| {
        git(cwd, &["config", "--type=bool", "--get", &key]).is_ok_and(|value| value == "true")
    })
}

/// Every value of a repeatable setting.
pub(super) fn settings(command: &Git, key: &str) -> Vec<String> {
    let stored = command
        .cwd
        .as_deref()
        .and_then(|cwd| git(cwd, &["config", "--get-all", key]).ok())
        .unwrap_or_default();
    let folded = key.to_ascii_lowercase();
    let inline = command.inline.iter().filter(|(k, _)| *k == folded);
    stored
        .lines()
        .map(str::to_owned)
        .chain(inline.map(|(_, value)| value.clone()))
        .collect()
}

/// Whether an explicitly configured hook folder lacks the pre-push hook.
pub(super) fn hooks_disabled(command: &Git) -> bool {
    let Some(cwd) = command.cwd.as_deref() else {
        return false;
    };
    let Ok(value) = git(cwd, &["config", "--get", "--type=path", "core.hooksPath"]) else {
        return false;
    };
    let root = git(cwd, &["rev-parse", "--show-toplevel"]).ok();
    let base = root.as_deref().map_or(cwd, Path::new);
    value.is_empty() || !base.join(&value).join("pre-push").is_file()
}

/// Whether every branch this dry run would name is outside the screened families.
pub(super) fn unprotected(push: &Push<'_>, command: &Git) -> bool {
    if command.fed || push.every {
        return false;
    }
    let branches = match push.refspecs.is_empty() {
        true if push.tags => Some(Vec::new()),
        true => defaults(push, command),
        false => destinations(&push.refspecs, command).and_then(|mut found| {
            found.extend(mapped(push, command)?);
            Some(found)
        }),
    };
    branches.is_some_and(|branches| {
        branches.iter().all(|branch| {
            let name = branch.strip_prefix("refs/").unwrap_or(branch);
            let name = name.strip_prefix("heads/").unwrap_or(name);
            !SCREEN_DRY_RUN.iter().any(|family| name.starts_with(family))
        })
    })
}

/// The checked-out branch, `None` when detached or unreadable.
pub(super) fn current(command: &Git) -> Option<String> {
    let cwd = command.cwd.as_deref()?;
    git(cwd, &["symbolic-ref", "--quiet", "HEAD"])
        .ok()?
        .strip_prefix("refs/heads/")
        .map(str::to_owned)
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

/// The remote a push goes to.
pub(super) fn remote(push: &Push<'_>, command: &Git, branch: Option<&str>) -> String {
    push.repository
        .map(str::to_owned)
        .or_else(|| setting(command, &format!("branch.{}.pushRemote", branch?)))
        .or_else(|| setting(command, "remote.pushDefault"))
        .or_else(|| setting(command, &format!("branch.{}.remote", branch?)))
        .or_else(|| {
            let remotes = git(command.cwd.as_deref()?, &["remote"]).ok()?;
            let mut names = remotes.lines();
            let only = names.next()?;
            names.next().is_none().then(|| only.to_owned())
        })
        .unwrap_or_else(|| "origin".into())
}

/// Where configuration can also send an explicit refspec that names no destination.
fn mapped(push: &Push<'_>, command: &Git) -> Option<Vec<String>> {
    let mut plain = Vec::new();
    let mut words = push.refspecs.iter();
    while let Some(&word) = words.next() {
        if word == "tag" {
            words.next();
        } else if !word.contains(':') {
            plain.push(word.strip_prefix('+').unwrap_or(word));
        }
    }
    if plain.is_empty() {
        return Some(Vec::new());
    }
    command.cwd.as_deref()?;
    let branch = current(command);
    let remote = remote(push, command, branch.as_deref());
    if expands(&remote) {
        return None;
    }
    let configured = settings(command, &format!("remote.{remote}.push"));
    let refspecs: Vec<&str> = configured.iter().map(String::as_str).collect();
    let mut found = destinations(&refspecs, command)?;
    if matches!(
        setting(command, "push.default").as_deref(),
        Some("upstream" | "tracking")
    ) {
        for name in plain {
            let name = match name {
                "HEAD" | "@" => branch.as_deref()?,
                _ => name.strip_prefix("refs/heads/").unwrap_or(name),
            };
            found.extend(setting(command, &format!("branch.{name}.merge")));
        }
    }
    Some(found)
}

/// What a push without refspecs updates under the repository's settings.
fn defaults(push: &Push<'_>, command: &Git) -> Option<Vec<String>> {
    command.cwd.as_deref()?;
    let branch = current(command)?;
    let remote = remote(push, command, Some(&branch));
    if expands(&remote) || mirrors(command, &remote) {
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
