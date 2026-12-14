//! Import commit identities from a git-filter-repo rewrite without editing keeper evidence.

mod storage;

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

type Pairs = BTreeMap<String, String>;

struct CommitMap {
    digest: String,
    pairs: Pairs,
}

impl CommitMap {
    /// Hash the exact file and validate its header and full object names.
    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let mut lines = std::str::from_utf8(bytes)
            .map_err(|_| "commit-map is not UTF-8")?
            .lines();
        if !lines
            .next()
            .is_some_and(|line| line.split_ascii_whitespace().eq(["old", "new"]))
        {
            return Err("commit-map header must be 'old new'".into());
        }
        let mut pairs = Pairs::new();
        let mut width = None;
        for (index, line) in lines.enumerate() {
            let mut fields = line.split_ascii_whitespace();
            let valid = match (fields.next(), fields.next(), fields.next()) {
                (Some(old), Some(new), None)
                    if is_oid(old) && is_oid(new) && old.len() == new.len() && !is_zero(old) =>
                {
                    old.len() == *width.get_or_insert(old.len())
                        && pairs.insert(old.into(), new.into()).is_none()
                }
                _ => false,
            };
            if !valid {
                return Err(format!(
                    "invalid or duplicate commit-map line {}",
                    index + 2
                ));
            }
        }
        if pairs.is_empty() {
            return Err("commit-map has no pairs".into());
        }
        Ok(Self {
            digest: format!("{:x}", Sha256::digest(bytes)),
            pairs,
        })
    }
}

/// A full lowercase Git SHA-1 or SHA-256 object name.
fn is_oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Git filter-repo uses the all-zero object name for a removed commit.
fn is_zero(value: &str) -> bool {
    value.bytes().all(|byte| byte == b'0')
}

struct Aliases {
    pairs: Pairs,
    resolved: BTreeMap<String, Option<String>>,
}

impl Aliases {
    /// Combine prior and proposed aliases, keeping identity rows as audit records.
    fn from_pairs<'a>(
        rows: impl IntoIterator<Item = (&'a String, &'a String)>,
    ) -> Result<Self, String> {
        let mut pairs = Pairs::new();
        for (old, new) in rows {
            match pairs.get(old) {
                Some(previous) if previous != old && previous != new && new != old => {
                    return Err(format!("conflicting commit aliases for {old}"));
                }
                Some(_) if old == new => {}
                _ => {
                    pairs.insert(old.clone(), new.clone());
                }
            }
        }
        let mut resolved = BTreeMap::new();
        for old in pairs.keys() {
            let mut path = BTreeSet::new();
            let mut current = old;
            let target = loop {
                if let Some(target) = resolved.get(current) {
                    break Option::<String>::clone(target);
                }
                if !path.insert(current) {
                    return Err(format!("commit alias cycle at {current}"));
                }
                match pairs.get(current) {
                    Some(next) if is_zero(next) => break None,
                    Some(next) if next != current => current = next,
                    _ => break Some(current.clone()),
                }
            };
            for entry in path {
                resolved.insert(entry.clone(), target.clone());
            }
        }
        Ok(Self { pairs, resolved })
    }

    /// Return the usable Git object name, preserving unmapped object names.
    fn resolve<'a>(&'a self, sha: &'a str) -> Option<&'a str> {
        match self.resolved.get(sha) {
            Some(target) => target.as_deref(),
            None => Some(sha),
        }
    }

    /// Summarize evidence coverage under this alias graph.
    fn audit(&self, evidence: impl IntoIterator<Item = String>) -> Audit {
        let mut report = Audit::default();
        for sha in evidence {
            report.evidence_rows += 1;
            if !self.pairs.contains_key(&sha) {
                report.unmapped_shas.insert(sha);
            } else if self.resolve(&sha).is_none() {
                report.removed_shas.insert(sha);
            } else {
                report.mapped_evidence_rows += 1;
            }
        }
        report
    }
}

#[derive(Default, Serialize)]
struct Audit {
    evidence_rows: usize,
    mapped_evidence_rows: usize,
    unmapped_shas: BTreeSet<String>,
    removed_shas: BTreeSet<String>,
}

const USAGE: &str = "usage: plangraph keeper commit-map load --project NAME --file FILE [--dry-run]\n       plangraph keeper commit-map ancestor --project NAME --repo DIR --ancestor SHA --descendant SHA";

/// Load a filter-repo map or compare two historical object names in a rewritten checkout.
pub fn cli(env: &BTreeMap<String, String>, args: &[String]) -> Result<serde_json::Value, String> {
    let (verb, options) = args.split_first().ok_or(USAGE)?;
    match (verb.as_str(), options) {
        ("load", [project_flag, project, file_flag, file, rest @ ..])
            if project_flag == "--project"
                && file_flag == "--file"
                && (rest.is_empty() || rest == ["--dry-run"]) =>
        {
            storage::load(env, project, Path::new(file), !rest.is_empty())
        }
        (
            "ancestor",
            [project_flag, project, repo_flag, repo, ancestor_flag, ancestor, descendant_flag, descendant],
        ) if project_flag == "--project"
            && repo_flag == "--repo"
            && ancestor_flag == "--ancestor"
            && descendant_flag == "--descendant" =>
        {
            storage::ancestor(env, project, Path::new(repo), ancestor, descendant)
        }
        _ => Err(USAGE.into()),
    }
}
