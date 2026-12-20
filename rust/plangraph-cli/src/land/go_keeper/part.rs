use super::PartProof;
use crate::keeper_policy::{part_deliveries, trailer_values};
use pg_worker_core::host_command::{capture_with_environment, isolate_git};
use pg_worker_core::lane_delete::valid_sha;
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

#[derive(Deserialize, Default)]
pub(super) struct Repository(Option<PathBuf>, Option<String>);

/// Reuse the default-ref delivery read for every part candidate in the same request.
pub(super) struct Verifier<'a> {
    repo: &'a Repository,
    key: &'a str,
    expires: Instant,
    inventory: Option<Option<(String, Vec<String>)>>,
}

impl<'a> Verifier<'a> {
    pub(super) fn new(repo: &'a Repository, key: &'a str) -> Self {
        Self {
            repo,
            key,
            expires: Instant::now() + Duration::from_secs(8),
            inventory: None,
        }
    }

    pub(super) fn prove(&mut self, proof: PartProof<'_>) -> Option<String> {
        let (heads, tokens) = proof;
        let head = heads.first()?;
        let (repo, reference) = (self.repo.0.as_deref()?, self.repo.1.as_deref()?);
        let objects = Objects {
            repo,
            expires: self.expires,
        };
        let named = objects.named(head, tokens.iter().copied());
        if named.is_empty() {
            return None;
        }
        let (tip, deliveries) = self
            .inventory
            .get_or_insert_with(|| part_deliveries(repo, reference, self.key, self.expires).ok())
            .as_ref()?;
        let matched = objects.match_delivery(&named, deliveries)?;
        let merge = objects.introducing_merge(head, tip)?;
        objects
            .covers(&merge, self.key, &named)
            .then(|| matched.to_owned())
    }
}

struct Objects<'a> {
    repo: &'a Path,
    expires: Instant,
}

impl Objects<'_> {
    fn run(&self, args: &[&str]) -> Option<std::process::Output> {
        let mut command = Command::new("git");
        isolate_git(&mut command);
        command
            .current_dir(self.repo)
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .args(args);
        let remaining = self.expires.checked_duration_since(Instant::now())?;
        capture_with_environment(&mut command, remaining).ok()
    }

    fn output(&self, args: &[&str]) -> Option<String> {
        let output = self.run(args)?;
        output
            .status
            .success()
            .then(|| String::from_utf8(output.stdout).ok())?
    }

    fn within(&self, sha: &str, tip: &str) -> bool {
        self.run(&["merge-base", "--is-ancestor", "--end-of-options", sha, tip])
            .is_some_and(|output| output.status.success())
    }

    fn named<'a>(&self, head: &str, tokens: impl Iterator<Item = &'a str>) -> Vec<String> {
        tokens
            .filter_map(|token| {
                let revision = format!("{}^{{commit}}", token.trim_matches('`'));
                let part = self
                    .output(&[
                        "rev-parse",
                        "--verify",
                        "--quiet",
                        "--end-of-options",
                        &revision,
                    ])?
                    .trim()
                    .to_owned();
                (valid_sha(&part) && part != head && self.within(&part, head)).then_some(part)
            })
            .collect()
    }

    fn match_delivery<'a>(&self, named: &'a [String], deliveries: &[String]) -> Option<&'a str> {
        named
            .iter()
            .find(|part| {
                deliveries
                    .iter()
                    .any(|sha| valid_sha(sha) && self.within(sha, part))
            })
            .map(String::as_str)
    }

    fn introducing_merge(&self, head: &str, tip: &str) -> Option<String> {
        if !valid_sha(head) || !valid_sha(tip) {
            return None;
        }
        let parents = self.output(&["rev-list", "--parents", "-n1", "--end-of-options", head])?;
        if parents.split_whitespace().nth(2).is_some() {
            let own = self.output(&[
                "rev-list",
                "--first-parent",
                "--merges",
                "--reverse",
                "--end-of-options",
                &format!("{head}^..{tip}"),
            ])?;
            if own.lines().next() == Some(head) {
                return self.merge_with_committer(head);
            }
        }
        let range = format!("{head}..{tip}");
        let first = self.output(&[
            "rev-list",
            "--first-parent",
            "--merges",
            "--reverse",
            "--end-of-options",
            &range,
        ])?;
        let ancestry = self.output(&[
            "rev-list",
            "--merges",
            "--ancestry-path",
            "--end-of-options",
            &range,
        ])?;
        let ancestry: BTreeSet<_> = ancestry.lines().collect();
        let merge = first
            .lines()
            .find(|sha| valid_sha(sha) && ancestry.contains(*sha))?;
        let other_parent = self.run(&[
            "merge-base",
            "--is-ancestor",
            "--end-of-options",
            head,
            &format!("{merge}^1"),
        ])?;
        if other_parent.status.code() != Some(1) || !self.within(head, &format!("{merge}^2")) {
            return None;
        }
        self.merge_with_committer(merge)
    }

    fn merge_with_committer(&self, merge: &str) -> Option<String> {
        let who = self.output(&["show", "-s", "--format=%ce", "--end-of-options", merge])?;
        (!who.trim().is_empty()).then(|| merge.to_owned())
    }

    fn covers(&self, merge: &str, key: &str, named: &[String]) -> bool {
        let Some(log) = self.output(&[
            "log",
            "--format=%H%x1f%B%x1d",
            "--end-of-options",
            &format!("{merge}^2"),
            &format!("^{merge}^1"),
        ]) else {
            return false;
        };
        let bare = key.split_once(':').map_or(key, |(_, bare)| bare);
        log.split('\x1d')
            .filter_map(|line| line.trim_matches('\n').split_once('\x1f'))
            .all(|(sha, body)| {
                !trailer_values(body, "Plan-Item")
                    .iter()
                    .any(|name| name == key || name == bare)
                    || (valid_sha(sha) && named.iter().any(|part| self.within(sha, part)))
            })
    }
}
