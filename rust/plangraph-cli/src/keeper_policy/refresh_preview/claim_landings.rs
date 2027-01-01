//! Classify authored Plan-Item commits from immutable Git objects.
use crate::keeper_policy::{
    deploy_snapshot::objects::{Objects, Read},
    refresh_observations::item_id,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Instant,
};

pub(super) type Candidates = BTreeMap<String, Vec<Value>>;
pub(super) type Known = BTreeMap<String, Observation>;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct Observation {
    names: Vec<String>,
    subject: String,
    paths: Vec<String>,
}

impl Observation {
    /// Read one exact commit. Merge paths belong to the introducing range's individual commits.
    pub(super) fn read(objects: &mut Objects, sha: &str) -> Read<Self> {
        let names = objects.raw_plan_items(sha)?.as_ref().clone();
        let subject = objects
            .message(sha)?
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned();
        let mut paths = if names.is_empty() || objects.is_merge(sha)? {
            Vec::new()
        } else {
            objects
                .first_parent_diff(sha)?
                .iter()
                .map(|(_, path)| path.clone())
                .collect()
        };
        paths.sort_unstable();
        Ok(Self {
            names,
            subject,
            paths,
        })
    }

    /// Return only the item's own trailers from a diff containing a qualifying change.
    pub(super) fn delivery_names(&self) -> &[String] {
        if self.paths.iter().any(|path| !is_spec_path(path)) {
            &self.names
        } else {
            &[]
        }
    }

    /// Return the item trailers only when the diff touches more than records and tests.
    pub(super) fn code_names(&self) -> &[String] {
        if self
            .paths
            .iter()
            .any(|path| !is_spec_path(path) && !is_plan_changelog_or_test(path))
        {
            &self.names
        } else {
            &[]
        }
    }

    /// The changed paths that are more than records.
    pub(super) fn work_paths(&self) -> impl Iterator<Item = &String> {
        self.paths.iter().filter(|path| !is_spec_path(path))
    }

    /// Annotate the displayed candidate with the full immutable path observation.
    fn annotate(&self, commit: &mut Value) {
        if commit["subject"].is_null() {
            commit["subject"] = json!(self.subject);
        }
        commit["changed_paths"] = json!(self.paths);
    }
}

/// Match a qualified name and, when scoped to the item's repository, its legacy ID.
pub(super) fn names_item<'a>(
    mut names: impl Iterator<Item = &'a String>,
    key: &str,
    local: bool,
) -> bool {
    item_id(key).is_some_and(|bare| names.any(|name| name == key || local && name == bare))
}

pub(super) struct Projection {
    pub(super) deliveries: Candidates,
    pub(super) specs: BTreeMap<String, Value>,
    pub(super) known: Known,
    pub(super) complete: bool,
}

/// Project only fully read candidates and keep immutable observations available for retries.
pub(super) fn project(
    repo: &Path,
    mut deliveries: Candidates,
    mut known: Known,
    deadline: Instant,
) -> Projection {
    let seen: BTreeSet<_> = deliveries.values().flatten().filter_map(sha).collect();
    known.retain(|id, _| seen.contains(id.as_str()));
    if seen.len() != known.len() {
        if let Ok(mut objects) = Objects::open(repo, deadline) {
            for id in &seen {
                if Instant::now() >= deadline {
                    break;
                }
                if !known.contains_key(*id) {
                    if let Ok(observation) = Observation::read(&mut objects, id) {
                        known.insert((*id).to_owned(), observation);
                    }
                }
            }
        }
    }
    let complete = known.len() == seen.len();
    let mut specs = BTreeMap::new();
    for (key, commits) in &mut deliveries {
        commits.retain_mut(|commit| {
            let Some(observation) = sha(commit).and_then(|id| known.get(id)) else {
                return false;
            };
            if !names_item(observation.names.iter(), key, true) {
                return false;
            }
            observation.annotate(commit);
            if names_item(observation.delivery_names().iter(), key, true) {
                return true;
            }
            specs.entry(key.clone()).or_insert_with(|| commit.clone());
            false
        });
    }
    Projection {
        deliveries,
        specs,
        known,
        complete,
    }
}

/// Read the immutable commit ID from a candidate while retaining its original metadata.
pub(super) fn sha(commit: &Value) -> Option<&str> {
    let id = commit.get("sha")?.as_str()?;
    (matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(id)
}

/// Format the stale display for a verified trailer with no delivery.
pub(super) fn spec_hint(commit: &Value) -> Option<String> {
    Some(format!("trailer only {}", &sha(commit)?[..8]))
}

/// Recognize specifications, changelog fragments, done-point proofs and direct docs-map fragments.
fn is_spec_path(path: &str) -> bool {
    path.starts_with("docs/specs/")
        || path.starts_with("changelog.d/")
        || (path.starts_with("done.d/") && path.ends_with(".toml"))
        || path
            .strip_prefix("docs-map.d/")
            .is_some_and(|name| name.ends_with(".map") && !name.contains('/'))
}

/// Folders whose files are plans, tests or the data of tests.
const TEST_FOLDERS: [&str; 12] = [
    "plans",
    "test",
    "tests",
    "__tests__",
    "__snapshots__",
    "fixtures",
    "__fixtures__",
    "testdata",
    "test_data",
    "test-data",
    "test_fixtures",
    "test-fixtures",
];

/// Recognize the specifications, plans, changelogs and tests that prove no plain-merge landing.
fn is_plan_changelog_or_test(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", &path));
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    let document = matches!(extension, "" | "md" | "rst" | "txt");
    ["specs/", "spec/", "plan/", "docs/spec/", "docs/plan/"]
        .iter()
        .any(|folder| path.starts_with(folder))
        || folders
            .split('/')
            .any(|folder| TEST_FOLDERS.contains(&folder))
        || document
            && (stem == "changelog"
                || stem == "plan"
                || ["-plan", "_plan", ".plan"]
                    .iter()
                    .any(|end| stem.ends_with(end)))
        || name.starts_with("test_")
        || ["_test", "_tests", "_test_support", ".test", ".spec"]
            .iter()
            .any(|end| stem.ends_with(end))
        || matches!(name, "tests.rs" | "conftest.py")
}

#[cfg(test)]
mod tests {
    use super::is_plan_changelog_or_test;

    /// Every kind of record or test is named, and ordinary delivery files are not.
    #[test]
    fn plan_changelog_and_test_paths() {
        for path in [
            "docs/plan/a.md",
            "work/plans/a.yaml",
            "PY-MIGRATION-PLAN.md",
            "CHANGELOG.md",
            "specs/a.md",
            "tests/a.py",
            "src/test_a.py",
            "src/a_test.go",
            "src/a/tests.rs",
            "web/a.spec.ts",
            "conftest.py",
            "rust/model/fixtures/transitions.json",
            "pkg/testdata/a.json",
            "web/__snapshots__/a.snap",
            "rust/src/git_test_support.rs",
        ] {
            assert!(is_plan_changelog_or_test(path), "{path}");
        }
        for path in [
            "src/plan.py",
            "src/spec/a.rs",
            "rust/src/writer_changelog.rs",
            "docs/PLAN-FORMAT.md",
            "src/testing.py",
            "docs/usage.md",
        ] {
            assert!(!is_plan_changelog_or_test(path), "{path}");
        }
    }
}

#[cfg(test)]
mod paperwork_tests {
    use super::Observation;

    #[test]
    fn a_proof_file_alone_delivers_nothing() {
        let delivered = |paths: &[&str]| {
            let observed = Observation {
                names: vec!["demo:A".into()],
                subject: String::new(),
                paths: paths.iter().map(|path| (*path).to_owned()).collect(),
            };
            !observed.delivery_names().is_empty()
        };
        assert!(!delivered(&["docs/specs/A.md", "done.d/demo/A.toml"]));
        assert!(delivered(&["done.d/demo/A.toml", "src/a.rs"]));
    }
}
