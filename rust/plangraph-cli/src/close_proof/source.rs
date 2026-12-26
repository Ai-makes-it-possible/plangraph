//! Read the pinned tree and the landing's CI run before entering a Keeper write.
use super::{source_report::Reports, Acceptance, Check, Item, NamedTest, TestProof};
use crate::ci_watch::github::{self, Gh, Github};
use pg_worker_core::host_command::{capture_before, isolate_git, output_before};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant, SystemTime},
};

const MAIN: &str = "refs/remotes/origin/main";

pub(crate) struct MainPin {
    directory: PathBuf,
    revision: String,
    packed: Option<(SystemTime, u64)>,
}

impl MainPin {
    /// Re-read the loose ref or require the same packed-ref file version without invoking Git.
    pub fn current(&self) -> bool {
        match fs::read_to_string(self.directory.join(MAIN)) {
            Ok(value) => value.trim() == self.revision,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.packed.is_some() && self.packed == self.packed_version()
            }
            Err(_) => false,
        }
    }

    pub fn revision(&self) -> &str {
        &self.revision
    }

    fn packed_version(&self) -> Option<(SystemTime, u64)> {
        let file = self.directory.join("packed-refs").metadata().ok()?;
        Some((file.modified().ok()?, file.len()))
    }
}

pub(crate) struct Source<'a> {
    pub repo: &'a Path,
    pub deadline: Instant,
}

impl Source<'_> {
    pub fn main(&self) -> Result<MainPin, String> {
        let common = self.git(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
        let mut pin = MainPin {
            directory: PathBuf::from(common.trim()),
            revision: String::new(),
            packed: None,
        };
        let loose = pin.directory.join(MAIN);
        if !loose
            .try_exists()
            .map_err(|_| "cannot check the main ref")?
        {
            pin.packed = pin.packed_version();
        }
        let revision = self.git(&["rev-parse", "--verify", &format!("{MAIN}^{{commit}}")])?;
        pin.revision = revision.trim().into();
        if !crate::deploy_manifest::stamp::object_id(&pin.revision) || !pin.current() {
            return Err("main changed during proof preparation".into());
        }
        Ok(pin)
    }

    pub fn git(&self, args: &[&str]) -> Result<String, String> {
        let mut command = Command::new("git");
        isolate_git(&mut command);
        command.current_dir(self.repo).args(args);
        let bytes = output_before(&mut command, Duration::from_secs(5), Some(self.deadline))
            .map_err(|_| "required Git object is unavailable")?;
        String::from_utf8(bytes).map_err(|_| "Git object is unreadable".into())
    }

    pub fn contains(&self, merge: &str, revision: &str) -> bool {
        self.ancestry(merge, revision) == Ok(true)
    }

    /// Distinguish an uninstalled merge from an ancestry lookup failure.
    pub fn ancestry(&self, merge: &str, revision: &str) -> Result<bool, String> {
        let mut command = Command::new("git");
        command
            .current_dir(self.repo)
            .args(["merge-base", "--is-ancestor", merge, revision]);
        let answer = capture_before(&mut command, Duration::from_secs(5), Some(self.deadline))
            .map_err(|_| "cannot check landing ancestry")?;
        match answer.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err("cannot check landing ancestry".into()),
        }
    }

    /// Use the longest watch required by any merge belonging to this item.
    pub fn watch_seconds<'a>(
        &self,
        merges: impl IntoIterator<Item = &'a str>,
    ) -> Result<u64, String> {
        let mut watch = super::watch_seconds("");
        for merge in merges {
            let paths = self.git(&[
                "diff",
                "--name-only",
                "--no-renames",
                &format!("{merge}^"),
                merge,
                "--",
            ])?;
            watch = watch.max(super::watch_seconds(&paths));
        }
        Ok(watch)
    }

    /// Read every artifact named by a repository path in the pinned main tree.
    pub fn research_file(&self, main: &str, point: &str) -> Option<String> {
        let mut paths = Vec::new();
        for path in point.split('`').skip(1).step_by(2).filter(|path| {
            !path.is_empty()
                && !path.starts_with('-')
                && (Path::new(path).extension().is_some()
                    || path.contains('/')
                    || !path.contains(char::is_whitespace))
        }) {
            if !pg_worker_core::review_split::valid_diff_path(path) || path.contains(':') {
                return None;
            }
            let entry = self
                .git(&["ls-tree", "-z", main, "--", &format!(":(literal){path}")])
                .ok()?;
            if !entry.starts_with("100644 blob ")
                || entry.strip_suffix('\0')?.split_once('\t')?.1 != path
            {
                return None;
            }
            let content = self.git(&["show", &format!("{main}:{path}")]).ok()?;
            if content.trim().is_empty() {
                return None;
            }
            paths.push(path);
        }
        (!paths.is_empty()).then(|| paths.join(", "))
    }

    /// Check a named case against the same pinned tree used to read the declaration.
    pub fn has_test(&self, revision: &str, test: &NamedTest) -> bool {
        self.test_src(revision, test)
            .is_ok_and(|text| named_test(test, &text))
    }

    /// Validate the declaration against the deployed inventory and test sources on main.
    pub fn validate_plan(&self, revision: &str, plan: &Acceptance) -> Result<(), String> {
        use crate::deploy_manifest::{Manifest, MANIFEST_PATH};
        let inventory = std::cell::OnceCell::new();
        let validated = plan.validate_sources(
            |test| self.has_test(revision, test),
            |program| {
                inventory
                    .get_or_init(|| {
                        self.git(&["show", &format!("{revision}:{MANIFEST_PATH}")])
                            .and_then(|text| Manifest::parse(&text))
                    })
                    .as_ref()
                    .is_ok_and(|manifest| super::acceptance_inventory::deployed(manifest, program))
            },
        );
        if let Some(Err(error)) = inventory.into_inner() {
            return Err(error);
        }
        validated
    }

    /// Read the exact source recorded in a Git tree.
    fn test_src(&self, revision: &str, test: &NamedTest) -> Result<String, String> {
        self.git(&["show", &format!("{revision}:{}", test.file)])
    }

    /// Distinguish a missing declaration in a readable tree from any read or parse failure.
    pub fn plan(&self, main: &str, key: &str) -> Result<Option<Acceptance>, String> {
        let (_, id) = key.split_once(':').ok_or("invalid acceptance key")?;
        let file = format!("acceptance.d/{id}.toml");
        let entry = self.git(&["ls-tree", main, "--", &file])?;
        if entry.is_empty() {
            return Ok(None);
        }
        if !entry.starts_with("100644 blob ") {
            return Err("acceptance declaration is not a regular file".into());
        }
        let bytes = self.git(&["show", &format!("{main}:{file}")])?;
        let plan = Acceptance::parse(id, bytes.as_bytes())?;
        if plan.key() != key {
            return Err("acceptance declaration is for another item".into());
        }
        Ok(Some(plan))
    }

    /// Verify the recorded merge run or find the green workflow run at the merge commit.
    pub fn merge_run(&self, repository: &str, merge: &str, run: Option<u64>) -> Option<u64> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        let mut gh = Gh {
            repo: repository.into(),
        };
        github::bounded(left, || {
            if let Some(run) = run {
                let value = gh.value(&format!("actions/runs/{run}")).ok()?;
                return green_run(&value, repository, merge, true).filter(|id| *id == run);
            }
            let path = format!("actions/workflows/tests.yml/runs?head_sha={merge}&per_page=30");
            let rows = gh.page(&path, Some("workflow_runs")).ok()?;
            // Push runs can attest CI, but only the queue runs the full Rust shards.
            rows.iter()
                .filter(|row| queue_run(row))
                .chain(rows.iter().filter(|row| !queue_run(row)))
                .find_map(|value| green_run(value, repository, merge, false))
        })
    }

    /// Find green runs on main after at least one landing of the item.
    fn later_runs(
        &self,
        repository: &str,
        merges: &[(&str, Option<u64>)],
        main: &str,
    ) -> Vec<(u64, String)> {
        let mut gh = Gh {
            repo: repository.into(),
        };
        let rows = github::bounded(
            self.deadline.saturating_duration_since(Instant::now()),
            || {
                gh.page(
                    "actions/workflows/tests.yml/runs?event=merge_group&status=success&per_page=30",
                    Some("workflow_runs"),
                )
            },
        )
        .unwrap_or_default();
        rows.iter()
            .filter_map(|row| {
                if !queue_run(row) {
                    return None;
                }
                let revision = row["head_sha"]
                    .as_str()
                    .filter(|sha| crate::deploy_manifest::stamp::object_id(sha))?;
                let id = green_run(row, repository, revision, false)?;
                (self.contains(revision, main)
                    && merges
                        .iter()
                        .any(|(merge, run)| Some(id) != *run && self.contains(merge, revision)))
                .then(|| (id, revision.to_owned()))
            })
            .collect()
    }

    /// Prove each test once and share report downloads across all of the item's merges.
    pub fn tests(
        &self,
        repository: &str,
        main: &str,
        merges: &[(&str, Option<u64>)],
        plan: &Acceptance,
        item: &Item<'_>,
    ) -> (Vec<TestProof>, Vec<String>) {
        let mut proofs = Vec::new();
        let mut missing = Vec::new();
        let mut reports = BTreeMap::<u64, Reports>::new();
        let mut later = None;
        for point in super::points(item.done) {
            let Some(Check::Test(test)) = plan.check(point.words) else {
                continue;
            };
            let Ok(current) = self.test_src(main, test).and_then(|source| {
                named_test(test, &source)
                    .then_some(source)
                    .ok_or_else(|| "test is absent".into())
            }) else {
                missing.push(format!(
                    "check {} in {} is missing from the pinned main tree",
                    test.name, test.file
                ));
                continue;
            };
            let mut passed = |revision: &str, id| {
                self.test_src(revision, test)
                    .is_ok_and(|source| source == current)
                    && reports
                        .entry(id)
                        .or_insert_with(|| Reports::download(repository, id, self.deadline))
                        .passed(self, revision, test)
            };
            let proved = merges
                .iter()
                .find_map(|(merge, run)| run.filter(|id| passed(merge, *id)))
                .or_else(|| {
                    later
                        .get_or_insert_with(|| self.later_runs(repository, merges, main))
                        .iter()
                        .find_map(|(id, revision)| passed(revision, *id).then_some(*id))
                });
            let Some(report_run) = proved else {
                missing.push(format!(
                    "check {} in {} has no passing report from a merge or later main",
                    test.name, test.file
                ));
                continue;
            };
            proofs.push(TestProof {
                test: test.clone(),
                run: report_run,
                point: point.words.into(),
                acceptance_digest: plan.digest().into(),
            });
        }
        (proofs, missing)
    }
}

/// A run of the main merge queue can carry full Rust reports.
pub(super) fn queue_run(run: &Value) -> bool {
    run["event"] == "merge_group"
        && run["head_branch"]
            .as_str()
            .is_some_and(|branch| branch.starts_with("gh-readonly-queue/main/"))
}

/// Trust a queue SHA different from the merge only when its run ID came from the landing.
fn green_run(run: &Value, repository: &str, merge: &str, pinned: bool) -> Option<u64> {
    let branch = run["head_branch"].as_str()?;
    let event = run["event"].as_str()?;
    let on_main = event == "push" && branch == "main" && run["head_sha"] == merge;
    let queue = queue_run(run) && (pinned || run["head_sha"] == merge);
    (run["status"] == "completed"
        && run["conclusion"] == "success"
        && run["path"] == ".github/workflows/tests.yml"
        && run["head_repository"]["full_name"]
            .as_str()?
            .eq_ignore_ascii_case(repository)
        && (on_main || queue))
        .then(|| run["id"].as_u64())
        .flatten()
        .filter(|id| *id != 0)
}

/// Match regular test declarations, with the local name at the end of a qualified selector.
pub fn named_test(test: &NamedTest, source: &str) -> bool {
    let name = test.name.rsplit("::").next().unwrap_or_default();
    let mut rust_attribute = false;
    for line in source.lines().map(str::trim) {
        match Path::new(&test.file)
            .extension()
            .and_then(|ext| ext.to_str())
        {
            Some("rs") => {
                if line == "#[test]"
                    || line == "#[tokio::test]"
                    || line.starts_with("#[tokio::test(")
                {
                    rust_attribute = true;
                } else if !(line.starts_with("#[") || line.starts_with("///") || line.is_empty()) {
                    if rust_attribute
                        && (line.starts_with(&format!("fn {name}("))
                            || line.starts_with(&format!("async fn {name}(")))
                    {
                        return true;
                    }
                    rust_attribute = false;
                }
            }
            Some("py")
                if name.starts_with("test_") && line.starts_with(&format!("def {name}(")) =>
            {
                return true
            }
            _ => {}
        }
    }
    false
}

#[test]
fn main_pin_refuses_a_changed_ref() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(MAIN);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let revision = "a".repeat(40);
    fs::write(&path, &revision).unwrap();
    let pin = MainPin {
        directory: dir.path().into(),
        revision,
        packed: None,
    };
    assert!(pin.current());
    fs::write(&path, "b".repeat(40)).unwrap();
    assert!(!pin.current());
}

#[cfg(test)]
#[path = "source_tests.rs"]
mod tests;
