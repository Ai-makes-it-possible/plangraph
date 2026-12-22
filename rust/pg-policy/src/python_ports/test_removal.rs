//! Attribute protected Python case removals and require committed parity evidence.
mod cases;
mod git_history;
mod rust_tests;
mod table;

use cases::{Case, Inventory, Test};
use git_history::{changes, oid, read, read_blob, replay, tree_entries, PathChange};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use table::Key;

const ACTIVATION: &str = "rust/pg-policy/src/python_ports/test_removal.rs";

/// Match the Python test conventions of both the port and trailer gates.
fn test_file(path: &str) -> bool {
    super::test_file(path)
        || (path.ends_with(".py")
            && (path.split('/').any(|part| part == "test")
                || path.ends_with(".test.py")
                || path.ends_with(".spec.py")))
}

/// Parse Python test identities at a tree without importing candidate code.
fn inventory(root: &Path, rev: &str, path: &str) -> Result<Inventory, String> {
    read_blob(root, rev, path)?.map_or(Ok(Inventory::default()), |source| {
        cases::inventory(&source).map_err(|error| format!("{rev}:{path}: {error}"))
    })
}

/// Detect fixtures or collection hooks that make a static case inventory insufficient.
fn statically_collectable(
    root: &Path,
    revision: &str,
    path: &str,
    old: &Inventory,
    test: &Test,
) -> Result<bool, String> {
    let supported = |inventory: &Inventory| {
        !inventory.dynamic_collection
            && !test
                .fixtures
                .iter()
                .any(|name| inventory.dynamic_fixtures.contains_key(name))
    };
    if !supported(old) {
        return Ok(false);
    }
    let mut parent = Path::new(path).parent();
    while let Some(dir) = parent {
        let hook = dir.join("conftest.py");
        let hook = hook.to_str().ok_or("invalid Python fixture path")?;
        if !supported(&inventory(root, revision, hook)?) {
            return Ok(false);
        }
        parent = dir.parent();
    }
    Ok(true)
}

struct Range<'a> {
    root: &'a Path,
    base: &'a str,
    head: &'a str,
}

impl Range<'_> {
    /// Compare one relevant tree pair and retain only eligible cases absent at the final tip.
    fn removed(
        &self,
        revision: &str,
        old: &str,
        eligibility: &str,
        include: impl Fn(&PathChange) -> bool,
    ) -> Result<BTreeMap<Key, Case>, String> {
        let mut removed = BTreeMap::new();
        let changes_here = changes(self.root, old, revision)?;
        let mut eligible_renames = None;
        let mut tip_renames = None;
        for change in changes_here {
            if !test_file(&change.old) || !include(&change) {
                continue;
            }
            let before = inventory(self.root, old, &change.old)?;
            let after = if test_file(&change.new) {
                inventory(self.root, revision, &change.new)?
            } else {
                Inventory::default()
            };
            if before.tests.iter().all(|(name, test)| {
                after
                    .tests
                    .get(name)
                    .is_some_and(|retained| retained.definition == test.definition)
            }) {
                continue;
            }
            let base_path = if old == eligibility {
                &change.old
            } else {
                if eligible_renames.is_none() {
                    eligible_renames = Some(changes(self.root, eligibility, old)?);
                }
                eligible_renames
                    .as_ref()
                    .unwrap()
                    .iter()
                    .find(|rename| rename.new == change.old)
                    .map_or(&change.old, |rename| &rename.old)
            };
            let eligible = inventory(self.root, eligibility, base_path)?;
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
            let tip = if test_file(tip_path) {
                inventory(self.root, self.head, tip_path)?
            } else {
                Inventory::default()
            };
            for (name, test) in &before.tests {
                let Some(original) = eligible.tests.get(name) else {
                    continue;
                };
                let present = after.tests.get(name);
                let final_test = tip.tests.get(name);
                if [present, final_test]
                    .into_iter()
                    .flatten()
                    .any(|t| t.definition == test.definition)
                {
                    continue;
                }
                let details =
                    |reason: &str| format!("FAIL {revision}: {}::{name}: {reason}", change.old);
                let prior = test.cases.as_ref().map_err(|error| details(error))?;
                let eligible_cases = remaining(Some(original)).map_err(details)?;
                let now = remaining(present).map_err(details)?;
                let final_cases = remaining(final_test).map_err(details)?;
                for case in prior {
                    if !eligible_cases.iter().any(|other| case.same(other))
                        || now.iter().chain(final_cases).any(|other| case.same(other))
                    {
                        continue;
                    }
                    if !statically_collectable(self.root, old, &change.old, &before, test)? {
                        return Err(details("requires static fixture and collection inventory"));
                    }
                    let key = Key {
                        path: change.old.clone(),
                        test: name.clone(),
                        case: case.index.clone(),
                    };
                    removed.insert(key, case.clone());
                }
            }
        }
        Ok(removed)
    }
}

/// Return case membership for one test, preserving the original enumeration error.
fn remaining(test: Option<&Test>) -> Result<&[Case], &str> {
    test.map_or(Ok(&[]), |t| t.cases.as_deref().map_err(String::as_str))
}

/// Combine per-parent resolution evidence without merging distinct cases under one key.
fn combine(
    all: &mut BTreeMap<Key, Case>,
    more: BTreeMap<Key, Case>,
    revision: &str,
) -> Result<(), String> {
    for (key, case) in more {
        if all.get(&key).is_some_and(|prior| !prior.same(&case)) {
            return Err(format!(
                "FAIL {revision}: ambiguous parity attribution for {key}"
            ));
        }
        all.insert(key, case);
    }
    Ok(())
}

/// Require rows introduced by the attributed commit and retained at the exact range head.
fn validate(
    range: &Range<'_>,
    revision: &str,
    parents: &[&str],
    removed: &BTreeMap<Key, Case>,
    diagnostics: &mut Vec<String>,
) -> Result<(), String> {
    let current = table::read(range.root, revision)?;
    let prior = parents
        .iter()
        .map(|parent| table::read(range.root, parent))
        .collect::<Result<Vec<_>, _>>()?;
    let tip = table::read(range.root, range.head)?;
    let mut covered = BTreeSet::new();
    for (identity, row) in &current {
        if prior.iter().any(|table| table.get(identity) == Some(row)) {
            continue;
        }
        let (path, key) = identity;
        let result = if !removed.contains_key(key) || !covered.insert(key) {
            Err("unknown or duplicate removed Python case".into())
        } else if tip.get(identity) != Some(row) {
            Err("parity row disappeared or changed before the range head".into())
        } else {
            table::verify(range.root, [revision, range.head], row)
        };
        if let Err(error) = result {
            diagnostics.push(format!("FAIL {revision}: {path}: {key}: {error}"));
        }
    }
    for key in removed.keys().filter(|key| !covered.contains(key)) {
        diagnostics.push(format!("FAIL {revision}: missing parity row for {key}"));
    }
    Ok(())
}

/// Check a Git range with the same activation boundary as the required native policy.
pub(crate) fn check(root: &Path, base: &str, head: &str) -> Result<Vec<String>, String> {
    if !oid(base) || !oid(head) {
        return Err("test removal requires full base and head object IDs".into());
    }
    if tree_entries(root, base, ACTIVATION)?.is_empty() {
        return Ok(Vec::new());
    }
    let range = Range { root, base, head };
    let interval = format!("{base}..{head}");
    let history = read(
        root,
        &[
            "log",
            "--full-history",
            "--format=%H %P",
            &interval,
            "--",
            "*.py",
            "docs/test-parity/",
        ],
    )?;
    let mut diagnostics = Vec::new();
    let landing = read(root, &["rev-list", "--first-parent", "--merges", &interval])?;
    let base_lineage = if landing.is_empty()
        && !history
            .lines()
            .any(|line| line.split_whitespace().count() > 2)
    {
        String::new()
    } else {
        read(root, &["rev-list", "--first-parent", base])?
    };
    for line in history.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        let (rev, parents) = fields
            .split_first()
            .ok_or("missing test history revision")?;
        let removed = match parents {
            [parent] => range.removed(rev, parent, range.base, |_| true)?,
            [first, second] => {
                let (tree, conflicts) = replay(root, first, second)?;
                let sync = !landing.lines().any(|sha| sha == *rev)
                    && base_lineage.lines().any(|sha| sha == *second);
                let conflicted = |change: &PathChange| {
                    conflicts.contains(&change.old) || conflicts.contains(&change.new)
                };
                let mut removed =
                    range.removed(rev, &tree, if sync { base } else { &tree }, |change| {
                        !conflicted(change)
                    })?;
                if !conflicts.is_empty() {
                    for parent in parents {
                        combine(
                            &mut removed,
                            range.removed(
                                rev,
                                parent,
                                if sync { base } else { parent },
                                conflicted,
                            )?,
                            rev,
                        )?;
                    }
                }
                removed
            }
            _ => {
                return Err(format!(
                    "FAIL {rev}: test removal attribution requires one or two parents"
                ))
            }
        };
        validate(&range, rev, parents, &removed, &mut diagnostics)?;
    }
    Ok(diagnostics)
}
