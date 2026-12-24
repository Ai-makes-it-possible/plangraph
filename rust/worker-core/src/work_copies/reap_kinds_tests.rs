//! One cleanup pass per kind: what ends a train or review copy, and the line its removal writes.
use super::super::checkout_path;
use super::{end_reviewed, pass, remove_disposable, CopyState, WorkCopy};
use crate::{git::git, testutil, work_disks::CheckoutKind, workspace_launch::git_worktree_path};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// A source repository, one managed root and the state directory with the run records.
struct Fixture {
    source: tempfile::TempDir,
    head: String,
    _layout: tempfile::TempDir,
    root: PathBuf,
    state: PathBuf,
}

impl Fixture {
    /// Prepare an empty managed root beside an empty run store.
    fn new() -> Self {
        let (source, head) = testutil::repo();
        let layout = tempfile::tempdir().unwrap();
        let base = git_worktree_path(&layout.path().canonicalize().unwrap());
        let (root, state) = (base.join("root"), base.join("state"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(state.join("runs")).unwrap();
        Self {
            source,
            head,
            _layout: layout,
            root,
            state,
        }
    }

    /// Clone the source the way a disposable producer does and return its registry row.
    fn copy(&self, kind: CheckoutKind, leaf: &str, state: CopyState) -> WorkCopy {
        let folder = match kind {
            CheckoutKind::Trains => "trains",
            _ => "review",
        };
        let tree = self.root.join("sample").join(folder).join(leaf);
        std::fs::create_dir_all(tree.parent().unwrap()).unwrap();
        git(
            self.source.path(),
            &[
                "clone",
                "--quiet",
                "--shared",
                "--",
                self.source.path().to_str().unwrap(),
                tree.to_str().unwrap(),
            ],
        )
        .unwrap();
        WorkCopy {
            host: "fixture".into(),
            project: "sample".into(),
            path: checkout_path(&tree).unwrap(),
            repository: Some(git_worktree_path(
                &self.source.path().canonicalize().unwrap(),
            )),
            kind,
            run_id: Some("run-verdict".into()),
            item_keys: Vec::new(),
            head: Some(self.head.clone()),
            creation_head: Some(self.head.clone()),
            state,
            size_bytes: 7,
            last_use: 0,
            present: true,
        }
    }

    /// Store the owning run's record.
    fn record(&self, record: &Value) {
        let run = self.state.join("runs/run-verdict");
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(run.join("record.json"), record.to_string()).unwrap();
    }

    /// Run the scheduled reaper's pass; `free` is its answer whether nothing uses a path.
    fn pass_when(&self, rows: &mut [WorkCopy], free: bool) -> crate::disk_hygiene::Report {
        let roots = [self.root.clone()];
        let end = Instant::now() + Duration::from_secs(20);
        let guard = |_: &Path| Ok(free);
        let remove = |row: &WorkCopy| {
            remove_disposable(row, &roots, Some(&self.state), end, guard, &|| true)?;
            Ok(row.size_bytes)
        };
        pass(
            rows,
            &roots,
            Some(&self.state),
            end,
            guard,
            |_| Ok(()),
            Some(remove),
        )
    }

    fn pass(&self, rows: &mut [WorkCopy]) -> crate::disk_hygiene::Report {
        self.pass_when(rows, true)
    }
}

#[test]
fn a_review_copy_is_removed_in_the_pass_after_its_verdict_is_stored() {
    let fixture = Fixture::new();
    let mut rows = [fixture.copy(CheckoutKind::Review, "reviewed", CopyState::Live)];
    let path = rows[0].path.clone();
    let stored = json!({"status":"completed","verdict":"pass","review_checkout":path});
    let with = |field: &str, value: Value| {
        let mut record = stored.clone();
        record[field] = value;
        record
    };
    for (case, record) in [
        ("no verdict", with("verdict", Value::Null)),
        ("undecided", with("verdict", json!("no_verdict"))),
        ("running", with("status", json!("running"))),
        ("unknown status", with("status", json!("strange"))),
        ("survivor", with("survivors", json!([12]))),
        ("other copy", with("review_checkout", json!(fixture.root))),
        ("unreadable", json!("not a record")),
    ] {
        fixture.record(&record);
        let report = fixture.pass(&mut rows);
        assert!(report.actions.is_empty(), "{case}: {report:?}");
        assert!(
            report.skipped[0].contains("still live"),
            "{case}: {report:?}"
        );
        assert!(path.is_dir(), "{case}");
    }

    fixture.record(&stored);
    testutil::write(&path, "notes.txt", "written by the reviewer\n");
    let report = fixture.pass(&mut rows);
    assert!(report.skipped[0].contains("working changes"), "{report:?}");
    assert!(path.join("notes.txt").is_file());

    std::fs::remove_file(path.join("notes.txt")).unwrap();
    rows[0].state = CopyState::Live;
    let report = fixture.pass_when(&mut rows, false);
    assert!(report.actions.is_empty() && path.is_dir(), "{report:?}");
    rows[0].state = CopyState::Live;
    let report = fixture.pass(&mut rows);
    assert_eq!(
        report.actions,
        [format!("removed {} bytes=7", path.display())]
    );
    assert!(!path.exists());
    let journal = std::fs::read_to_string(fixture.state.join("cleanup.ndjson")).unwrap();
    assert!(journal.contains("ended-disposable-work-copy"), "{journal}");
}

#[test]
fn a_review_copy_stays_live_when_its_end_cannot_be_recorded() {
    let fixture = Fixture::new();
    let mut rows = [fixture.copy(CheckoutKind::Review, "unrecorded", CopyState::Live)];
    fixture.record(&json!({"status":"completed","verdict":"fail",
        "review_checkout":rows[0].path}));
    let refused = |_: &Path| Err(std::io::Error::other("registry unavailable"));
    let later = Instant::now() + Duration::from_secs(60);
    let skipped = end_reviewed(&mut rows, Some(&fixture.state), later, refused);
    assert_eq!(rows[0].state, CopyState::Live);
    assert!(skipped[0].ends_with("registry unavailable"), "{skipped:?}");
    // A used-up budget records nothing more: the next pass does.
    let spent = end_reviewed(&mut rows, Some(&fixture.state), Instant::now(), |_| {
        panic!("recorded after the budget")
    });
    assert!(spent.is_empty() && rows[0].state == CopyState::Live);
}

#[test]
fn an_ended_train_copy_is_removed_in_one_pass_with_a_log_line() {
    let fixture = Fixture::new();
    let mut rows = [
        fixture.copy(CheckoutKind::Trains, "landed", CopyState::Ended),
        fixture.copy(CheckoutKind::Trains, "open", CopyState::Live),
    ];
    // A stored review verdict ends review copies only.
    fixture.record(&json!({"status":"completed","verdict":"pass",
        "review_checkout":rows[1].path}));
    let report = fixture.pass(&mut rows);
    assert_eq!(
        report.actions,
        [format!("removed {} bytes=7", rows[0].path.display())]
    );
    assert!(!rows[0].path.exists());
    assert!(rows[1].path.is_dir());
}
