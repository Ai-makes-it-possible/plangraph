//! The data repository of `decision record`: its log, the reserved ids and its own branches.
use super::{holds, recorded, with_row, Request};
use crate::land::finish_row::{self as rows, DECISIONS_LOG};
use crate::{decision_ledger::DecisionLog, land::finish::Host};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// Where the reserved ids live on the data remote.
const IDS: &str = "refs/decision-ids/";

/// The data repository, reached through the host.
pub(super) struct Repo<'a> {
    pub dir: &'a Path,
    pub host: &'a mut dyn Host,
}

impl Repo<'_> {
    pub(super) fn git(&mut self, args: &[&str]) -> Result<String, String> {
        run_git(self.host, self.dir, args)
    }

    /// The lock that identical calls, or all calls of this clone, share.
    pub(super) fn lock(&mut self, name: &str, wait: Duration) -> Result<std::fs::File, String> {
        let common = self.git(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
        crate::atomic::lock_for(&Path::new(common.trim()).join(name), wait)
            .map_err(|error| format!("cannot take the lock {name}: {error}"))
    }

    /// The decisions log on `main` of the remote.
    pub(super) fn main_log(&mut self) -> Result<String, String> {
        // Two calls of one clone must not move the tracking ref at once.
        let _lock = self.lock("decision-fetch", Duration::from_secs(300))?;
        self.git(&["fetch", "-q", "origin", "main"])?;
        self.git(&["show", &format!("refs/remotes/origin/main:{DECISIONS_LOG}")])
    }

    /// Every reserved id with the digest of the call that holds it.
    fn reservations(&mut self) -> Result<BTreeMap<u64, String>, String> {
        let listed = self.git(&["ls-remote", "origin", &format!("{IDS}*")])?;
        let mut reserved = BTreeMap::new();
        for (commit, name) in listed.lines().filter_map(|line| line.split_once('\t')) {
            let Some(id) = name
                .strip_prefix(IDS)
                .and_then(|id| id.strip_prefix("D-"))
                .and_then(|id| id.parse().ok())
            else {
                continue;
            };
            if self
                .git(&["cat-file", "-e", &format!("{commit}^{{commit}}")])
                .is_err()
            {
                self.git(&["fetch", "-q", "--no-write-fetch-head", "origin", name])?;
            }
            let message = self.git(&["log", "-1", "--format=%B", commit])?;
            reserved.insert(id, message.trim().to_owned());
        }
        Ok(reserved)
    }

    /// The id of this call: its own reservation, else the next free one. A new one is only
    /// taken when the readers would accept the row.
    pub(super) fn reserve(&mut self, request: &Request) -> Result<u64, String> {
        let own = request.digest();
        for _ in 0..50 {
            let log = self.main_log()?;
            let parsed = DecisionLog::parse(&log)?;
            let reserved = self.reservations()?;
            let mine = || {
                reserved
                    .iter()
                    .filter(|(_, digest)| **digest == own)
                    .map(|(id, _)| *id)
            };
            let kept = mine()
                .find(|id| holds(&parsed, *id, request))
                .or_else(|| mine().rfind(|id| recorded(&parsed, *id).is_empty()));
            if let Some(id) = kept {
                return Ok(id);
            }
            let highest = match reserved.keys().next_back() {
                Some(id) => id.checked_add(1).ok_or("the reserved ids are exhausted")?,
                None => 0,
            };
            let id = rows::next_decision(&[&parsed.prose()]).max(highest);
            with_row(&log, id, request)?;
            let tree = self.git(&["hash-object", "-w", "-t", "tree", "/dev/null"])?;
            let commit = self.git(&["commit-tree", tree.trim(), "-m", &own])?;
            let reference = format!("{IDS}D-{id}");
            let lease = format!("--force-with-lease={reference}:");
            let target = format!("{}:{reference}", commit.trim());
            match self.git(&["push", "-q", &lease, "origin", &target]) {
                Ok(_) => return Ok(id),
                // Refused because somebody else holds the id now; anything else is an error.
                Err(error) if !self.reservations()?.contains_key(&id) => {
                    return Err(format!("cannot reserve D-{id}: {}", first_line(&error)));
                }
                Err(_) => {}
            }
        }
        Err("every id tried was taken by another call".into())
    }

    /// Remove the local branch a killed call left, with the worktree that holds it.
    pub(super) fn clear_local(&mut self, branch: &str) -> Result<(), String> {
        let listed = self.git(&["worktree", "list", "--porcelain"])?;
        let reference = format!("branch refs/heads/{branch}");
        for block in listed.split("\n\n") {
            if !block.lines().any(|line| line == reference) {
                continue;
            }
            if let Some(tree) = block.lines().find_map(|l| l.strip_prefix("worktree ")) {
                self.git(&["worktree", "remove", "--force", tree])?;
            }
        }
        let local = format!("refs/heads/{branch}");
        if self.git(&["rev-parse", "--verify", "-q", &local]).is_ok() {
            self.git(&["branch", "-D", branch])?;
        }
        Ok(())
    }

    /// The commit of `main` that first held the row.
    pub(super) fn landed_in(&mut self, id: u64) -> Result<String, String> {
        let found = self.git(&[
            "log",
            "--first-parent",
            "--format=%H",
            &format!("-S| D-{id} |"),
            "refs/remotes/origin/main",
            "--",
            DECISIONS_LOG,
        ])?;
        match found.lines().last() {
            Some(commit) => Ok(commit.to_owned()),
            None => Ok(self
                .git(&["rev-parse", "refs/remotes/origin/main"])?
                .trim()
                .to_owned()),
        }
    }
}

/// One Git command in the data repository.
fn run_git(host: &mut dyn Host, dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir).args(args);
    host.run(command)
}

/// The first line of an error that says something.
pub(super) fn first_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("no reason given")
}
