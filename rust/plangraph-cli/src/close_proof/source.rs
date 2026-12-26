//! Read the pinned tree and the landing's CI run before entering a Keeper write.
use super::{Acceptance, Check, Item, NamedTest, TestProof};
use crate::ci_watch::github::{self, Gh, Github};
use pg_worker_core::host_command::{isolate_git, output_before};
use serde_json::Value;
use std::{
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
        self.git(&["merge-base", "--is-ancestor", merge, revision])
            .is_ok()
    }

    /// Read a named repository artifact from the pinned main tree.
    pub fn research_file(&self, main: &str, point: &str) -> Option<String> {
        point.split('`').skip(1).step_by(2).find_map(|path| {
            let path_ok = Path::new(path).extension().is_some()
                && pg_worker_core::review_split::valid_diff_path(path)
                && !path.contains(':');
            if !path_ok {
                return None;
            }
            let entry = self.git(&["ls-tree", main, "--", path]).ok()?;
            if !entry.starts_with("100644 blob ") || entry.trim_end().split_once('\t')?.1 != path {
                return None;
            }
            let content = self.git(&["show", &format!("{main}:{path}")]).ok()?;
            (!content.trim().is_empty()).then(|| path.to_owned())
        })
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

    pub fn merge_run(&self, repository: &str, merge: &str, run: Option<u64>) -> Option<u64> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        let mut gh = Gh {
            repo: repository.into(),
        };
        github::bounded(left, || {
            if let Some(run) = run {
                let value = gh
                    .value(&format!("repos/{repository}/actions/runs/{run}"))
                    .ok()?;
                return green_run(&value, repository, merge, true).filter(|id| *id == run);
            }
            let path = format!("repos/{repository}/actions/workflows/tests.yml/runs?head_sha={merge}&branch=main&per_page=30");
            gh.page(&path, Some("workflow_runs"))
                .ok()?
                .iter()
                .find_map(|value| green_run(value, repository, merge, false))
        })
    }

    /// A changed named test in the landed range is evidenced by this green run.
    pub fn tests(
        &self,
        repository: &str,
        merge: &str,
        run: u64,
        plan: &Acceptance,
        item: &Item<'_>,
    ) -> (Vec<TestProof>, Vec<String>) {
        let mut proofs = Vec::new();
        let mut missing = Vec::new();
        let mut reports = None;
        for point in super::points(item.done) {
            let Some(Check::Test(test)) = plan.check(point.words) else {
                continue;
            };
            let source = self.git(&["show", &format!("{merge}:{}", test.file)]);
            if !source.is_ok_and(|source| named_test(test, &source)) {
                missing.push(format!(
                    "check {} in {} is missing from the merge tree",
                    test.name, test.file
                ));
                continue;
            }
            let changed = self.git(&[
                "diff",
                "--name-only",
                &format!("{merge}^"),
                merge,
                "--",
                &test.file,
            ]);
            if !changed.is_ok_and(|paths| paths.lines().any(|file| file == test.file))
                && !reports
                    .get_or_insert_with(|| {
                        super::source_report::Reports::download(repository, run, self.deadline)
                    })
                    .passed(self, merge, test)
            {
                missing.push(format!(
                    "check {} in {} has no passing report for merge run {run}",
                    test.name, test.file
                ));
                continue;
            }
            proofs.push(TestProof {
                test: test.clone(),
                run,
                point: point.words.into(),
                acceptance_digest: plan.digest().into(),
            });
        }
        (proofs, missing)
    }
}

fn green_run(run: &Value, repository: &str, merge: &str, pinned: bool) -> Option<u64> {
    let branch = run["head_branch"].as_str()?;
    let event = run["event"].as_str()?;
    let on_main = event == "push" && branch == "main" && run["head_sha"] == merge;
    let queue = pinned && event == "merge_group" && branch.starts_with("gh-readonly-queue/main/");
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
