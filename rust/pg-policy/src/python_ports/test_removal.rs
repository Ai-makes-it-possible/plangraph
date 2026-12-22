//! Attribute protected Python case removals and require committed parity evidence.
mod cases;
mod collect;
mod collection;
mod git_history;
mod rust_tests;
mod strings;
mod table;

use cases::Case;
use collection::{Cache, Collected};
use git_history::{
    changes, oid, python_consumers, read, read_blob, replay, tree_entries, PathChange,
};
use std::{collections::BTreeMap, path::Path};
use table::Key;

const ACTIVATION: &str = "rust/pg-policy/src/python_ports/test_removal.rs";
const UNREADABLE: &str = "UNREADABLE";

/// Match the Python test conventions of both the port and trailer gates.
fn test_file(path: &str) -> bool {
    super::test_file(path)
        || (path.ends_with(".py")
            && (path.split('/').any(|part| part == "test")
                || path.ends_with(".test.py")
                || path.ends_with(".spec.py")))
}

struct Range<'a> {
    root: &'a Path,
    base: &'a str,
    head: &'a str,
    modules: Cache,
}

struct Attribution<'a> {
    eligible: &'a str,
    anchor: &'a str,
    parent: Option<usize>,
}

struct Removal {
    case: Option<Case>,
    revision: String,
}

type Removed = BTreeMap<Key, Removal>;

impl Range<'_> {
    /// Compare a relevant tree pair and retain eligible cases still absent at the final tip.
    fn removed(
        &mut self,
        revision: &str,
        old: &str,
        attribution: Attribution<'_>,
        include: impl Fn(&PathChange) -> bool,
    ) -> Result<Removed, String> {
        let mut changes_here = changes(self.root, old, revision)?;
        if !changes_here
            .iter()
            .any(|change| change.old.ends_with(".py") || change.new.ends_with(".py"))
        {
            return Ok(Removed::new());
        }
        let consumers = python_consumers(self.root, old, &changes_here)?;
        let unchanged_files: Vec<_> = consumers
            .into_iter()
            .filter(|file| {
                test_file(file)
                    && !changes_here
                        .iter()
                        .any(|change| change.old == *file || change.new == *file)
            })
            .map(|file| PathChange {
                old: file.clone(),
                new: file,
            })
            .collect();
        changes_here.extend(unchanged_files);
        let mut eligible_renames = None;
        let mut anchor_renames = None;
        let mut tip_renames = None;
        let mut removed = Removed::new();
        for change in changes_here {
            if !test_file(&change.old) || !include(&change) {
                continue;
            }
            let before = self.tests(old, &change.old)?;
            if before.is_empty() {
                continue;
            }
            let after = self.tests(revision, &change.new)?;
            if before
                .iter()
                .all(|(name, test)| same_collection(test, after.get(name)))
            {
                continue;
            }
            let base_path = prior_path(
                self.root,
                attribution.eligible,
                old,
                &change.old,
                &mut eligible_renames,
            )?;
            let anchor_path = prior_path(
                self.root,
                attribution.anchor,
                old,
                &change.old,
                &mut anchor_renames,
            )?;
            let eligible = self.tests(attribution.eligible, base_path)?;
            let anchor = self.tests(attribution.anchor, anchor_path)?;
            let tip_path = if revision == self.head {
                &change.new
            } else {
                if tip_renames.is_none() {
                    tip_renames = Some(changes(self.root, revision, self.head)?);
                }
                tip_renames
                    .as_ref()
                    .unwrap()
                    .iter()
                    .find(|rename| rename.old == change.new)
                    .map_or(&change.new, |rename| &rename.new)
            };
            let tip = self.tests(self.head, tip_path)?;
            for (name, test) in &before {
                let Some(original) = eligible.get(name) else {
                    continue;
                };
                let present = after.get(name);
                let final_test = tip.get(name);
                if same_collection(test, present) || same_collection(test, final_test) {
                    continue;
                }
                let (Some(prior), Some(original_cases), Some(now), Some(final_cases)) = (
                    test.cases.as_deref(),
                    original.cases.as_deref(),
                    remaining(present),
                    remaining(final_test),
                ) else {
                    record(
                        &mut removed,
                        &change.old,
                        name,
                        UNREADABLE.into(),
                        revision,
                        None,
                    );
                    continue;
                };
                for case in prior {
                    if !original_cases.iter().any(|other| case.same(other))
                        || now.iter().chain(final_cases).any(|other| case.same(other))
                    {
                        continue;
                    }
                    let canonical = anchor
                        .get(name)
                        .and_then(|test| test.cases.as_ref())
                        .and_then(|cases| cases.iter().find(|other| case.same(other)));
                    let index = canonical.map_or_else(
                        || {
                            attribution.parent.map_or_else(
                                || case.index.clone(),
                                |parent| format!("p{parent}:{}", case.index),
                            )
                        },
                        |item| item.index.clone(),
                    );
                    record(
                        &mut removed,
                        &change.old,
                        name,
                        index,
                        revision,
                        Some(case.clone()),
                    );
                }
            }
        }
        Ok(removed)
    }

    /// Read test collection only at real Python test paths.
    fn tests(&mut self, revision: &str, path: &str) -> Result<BTreeMap<String, Collected>, String> {
        if !test_file(path) {
            return Ok(BTreeMap::new());
        }
        collection::tests(self.root, revision, path, &mut self.modules)
    }
}

/// An absent test has no cases, while an opaque one cannot be enumerated.
fn remaining(test: Option<&Collected>) -> Option<&[Case]> {
    test.map_or(Some(&[]), |test| test.cases.as_deref())
}

/// Follow a rename from an attribution base to the old side.
fn prior_path<'a>(
    root: &Path,
    base: &str,
    old: &str,
    name: &'a str,
    renames: &'a mut Option<Vec<PathChange>>,
) -> Result<&'a str, String> {
    if base == old {
        return Ok(name);
    }
    if renames.is_none() {
        *renames = Some(changes(root, base, old)?);
    }
    Ok(renames
        .as_ref()
        .unwrap()
        .iter()
        .find(|rename| rename.new == name)
        .map_or(name, |rename| rename.old.as_str()))
}

/// Compare known case multisets or the committed sources for an opaque collection.
fn same_collection(old: &Collected, new: Option<&Collected>) -> bool {
    let Some(new) = new else { return false };
    match (&old.cases, &new.cases) {
        (Some(old), Some(new)) => old
            .iter()
            .all(|case| new.iter().any(|other| case.same(other))),
        (None, None) => old.signature == new.signature,
        _ => false,
    }
}

/// Retain a case's stable key and the commit that dropped it.
fn record(
    removed: &mut Removed,
    path: &str,
    test: &str,
    case: String,
    revision: &str,
    binding: Option<Case>,
) {
    removed.insert(
        Key {
            path: path.into(),
            test: test.into(),
            case,
        },
        Removal {
            case: binding,
            revision: revision.into(),
        },
    );
}

/// Combine the distinct case identities seen in replay and parent comparisons.
fn combine(all: &mut Removed, more: Removed) {
    for (key, removal) in more {
        if all.iter().any(|(other, prior)| {
            other.path == key.path
                && other.test == key.test
                && match (&prior.case, &removal.case) {
                    (Some(prior), Some(case)) => prior.same(case),
                    (None, None) => true,
                    _ => false,
                }
        }) {
            continue;
        }
        all.entry(key).or_insert(removal);
    }
}

/// Replay a merge, comparing conflicts independently against both parents.
fn merge(
    range: &mut Range<'_>,
    rev: &str,
    first: &str,
    second: &str,
    sync: bool,
) -> Result<Removed, String> {
    let (tree, conflicts) = replay(range.root, first, second)?;
    let conflicted =
        |change: &PathChange| conflicts.contains(&change.old) || conflicts.contains(&change.new);
    let stable = if sync { range.base } else { &tree };
    let mut removed = range.removed(
        rev,
        &tree,
        Attribution {
            eligible: stable,
            anchor: stable,
            parent: None,
        },
        |change| !conflicted(change),
    )?;
    if !conflicts.is_empty() {
        let anchor = if sync {
            range.base.to_owned()
        } else {
            read(range.root, &["merge-base", first, second])?
                .trim()
                .into()
        };
        for (index, parent) in [first, second].into_iter().enumerate() {
            let eligible = if sync { range.base } else { parent };
            let cases = range.removed(
                rev,
                parent,
                Attribution {
                    eligible,
                    anchor: &anchor,
                    parent: Some(index + 1),
                },
                conflicted,
            )?;
            combine(&mut removed, cases);
        }
    }
    Ok(removed)
}

/// Check a Git range with the same activation boundary as the required native policy.
pub(crate) fn check(root: &Path, base: &str, head: &str) -> Result<Vec<String>, String> {
    if !oid(base) || !oid(head) {
        return Err("test removal requires full base and head object IDs".into());
    }
    if tree_entries(root, base, ACTIVATION)?.is_empty() {
        return Ok(Vec::new());
    }
    let mut range = Range {
        root,
        base,
        head,
        modules: Cache::default(),
    };
    let interval = format!("{base}..{head}");
    let history = read(
        root,
        &[
            "log",
            "--reverse",
            "--full-history",
            "--format=%H %P",
            &interval,
            "--",
            "*.py",
        ],
    )?;
    let (landing, base_lineage) = if history
        .lines()
        .any(|line| line.split_whitespace().count() > 2)
    {
        (
            read(root, &["rev-list", "--first-parent", "--merges", &interval])?,
            read(root, &["rev-list", "--first-parent", base])?,
        )
    } else {
        (String::new(), String::new())
    };
    let mut removed = Removed::new();
    for line in history.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        let (rev, parents) = fields
            .split_first()
            .ok_or("missing test history revision")?;
        let cases = match parents {
            [parent] => range.removed(
                rev,
                parent,
                Attribution {
                    eligible: base,
                    anchor: base,
                    parent: None,
                },
                |_| true,
            )?,
            [first, second] => {
                let sync = !landing.lines().any(|sha| sha == *rev)
                    && base_lineage.lines().any(|sha| sha == *second);
                merge(&mut range, rev, first, second, sync)?
            }
            _ => {
                return Err(format!(
                    "FAIL {rev}: test removal attribution requires one or two parents"
                ))
            }
        };
        combine(&mut removed, cases);
    }
    table::validate(&range, removed)
}
