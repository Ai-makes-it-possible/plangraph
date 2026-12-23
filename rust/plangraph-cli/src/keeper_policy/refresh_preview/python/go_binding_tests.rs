//! The Keeper close: its own landing evidence carries the computed binding.
use crate::{
    keeper_policy::refresh_preview::{daemon::test_support::interpreter_with, Python},
    land::git,
    landing::{
        go_close::annotate,
        stored_verdicts::{Stored, Verdict},
    },
};
use pg_worker_core::review_split::digest;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Run the named test in a child that has the test interpreter's environment and, when given, its
/// own spawner state directory.
fn child(name: &str, state: Option<tempfile::TempDir>) -> Option<Python> {
    interpreter_with(module_path!(), name, |child| {
        let python = crate::test_python::command();
        crate::test_python::copy_command_env(&python, child);
        child
            .env("PG_SPAWND_PYTHON", python.get_program())
            .env_remove("PLANGRAPH_ROUTE_POLICY");
        if let Some(state) = &state {
            child.env("PLANGRAPH_STATE_DIR", state.path());
        }
        state
    })
}

/// A repository in which one reviewed commit reached main through a merge.
struct Landed {
    repo: PathBuf,
    base: String,
    head: String,
    merge: String,
}

impl Landed {
    /// The proof the Keeper holds for this landing, as pull request 7.
    fn proofs(&self) -> Value {
        json!([{"pr":7,"head":self.head,"merge_sha":self.merge,
            "merged_at":"2026-12-23T00:00:00Z"}])
    }
}

/// Run git in the fixture with a fixture identity.
fn run(repo: &Path, args: &[&str]) -> String {
    let identity = [
        "-c",
        "user.name=fixture",
        "-c",
        "user.email=fixture@example.invalid",
    ];
    git::out(repo, &[&identity[..], args].concat()).unwrap()
}

/// Build the landing under `root`; `extra` is content that only the merge commit carries.
fn landed(root: &Path, extra: Option<&str>) -> Landed {
    let repo = root.join("repo");
    fs::create_dir_all(&repo).unwrap();
    run(&repo, &["init", "-q", "-b", "main"]);
    run(&repo, &["commit", "-q", "--allow-empty", "-m", "base"]);
    let base = run(&repo, &["rev-parse", "HEAD"]);
    run(&repo, &["checkout", "-q", "-b", "topic"]);
    fs::write(repo.join("src.txt"), "change\n").unwrap();
    run(&repo, &["add", "-A"]);
    let message = "change\n\nWriter: claude-sonnet-5-5 session_fixture\nPlan-Item: demo:A";
    run(&repo, &["commit", "-q", "-m", message]);
    let head = run(&repo, &["rev-parse", "HEAD"]);
    run(&repo, &["checkout", "-q", "main"]);
    run(&repo, &["merge", "-q", "--no-ff", "--no-commit", "topic"]);
    if let Some(content) = extra {
        fs::write(repo.join("extra.txt"), content).unwrap();
        run(&repo, &["add", "-A"]);
    }
    run(&repo, &["commit", "-q", "-m", "Merge pull request #7"]);
    let merge = run(&repo, &["rev-parse", "HEAD"]);
    Landed {
        repo,
        base,
        head,
        merge,
    }
}

/// A store that runs the real evidence assembler and has no decision row at all.
const STORE: &str = r#"
from copy import copy
from plangraph.keeper.store_context import ContextMixin

class Git:
    def repo_path(self, project):
        return repo

class Store(ContextMixin):
    merge_close_decision = None

    def _adapter(self, name):
        return Git() if name == "git" else None

    def _merge_project(self, item):
        return "demo"

    def _landing_for(self, project, merge_sha):
        return {"merged_at": "2026-12-23T00:00:00Z", "checks": {"verified": True}}

    def _decision_snapshot(self, keys):
        return {"book": {"index": {}, "premise_index": {}}, "texts": {}, "standing": True}

store = Store()
"#;

/// Seal one accepted review of the landed head as the spawner stores it.
fn seal(state: &Path, landed: &Landed) {
    let dir = state.join("runs/run-pass");
    fs::create_dir_all(&dir).unwrap();
    let artifact = json!({"version":1,"run_id":"run-pass","attempt":1,"repository":"demo",
        "item_keys":["demo:A"],"base":landed.base,"head":landed.head,"part":null,
        "witness":{"family":"gpt"},"verdict":"PASS"})
    .to_string();
    fs::write(dir.join("checked-review-1.json"), &artifact).unwrap();
    let record = json!({"run_id":"run-pass","role":"review","status":"completed",
        "head_sha":landed.head,"effort_decision":"D-6804","served_family":"gpt",
        "given_writer_families":["claude"],
        "chosen_leg":{"id":"codex-gpt-6.2-sol-high","family":"gpt","effort":"high"},
        "checked_review_result":{"version":1,"attempt":1,
            "artifact_digest":digest(artifact.as_bytes())}});
    fs::write(dir.join("record.json"), record.to_string()).unwrap();
}

/// The store method the close calls returns the computed binding without a decision row.
#[test]
fn keeper_close_records_computed_go() {
    let state = Some(tempfile::tempdir().unwrap());
    let Some(py) = child("keeper_close_records_computed_go", state) else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let landed = landed(root.path(), None);
    seal(
        Path::new(&std::env::var_os("PLANGRAPH_STATE_DIR").unwrap()),
        &landed,
    );
    let namespace = py.dict().unwrap();
    let repo = py.text(landed.repo.to_str().unwrap()).unwrap();
    namespace
        .method("__setitem__", &[&py.text("repo").unwrap(), &repo])
        .unwrap();
    py.module("builtins")
        .unwrap()
        .method("exec", &[&py.text(STORE).unwrap(), &namespace])
        .unwrap();
    let store = namespace
        .method("__getitem__", &[&py.text("store").unwrap()])
        .unwrap();
    py.install_go_binding(&store).unwrap();
    py.install_go_binding(&store).unwrap();
    let view = py
        .module("copy")
        .unwrap()
        .method("copy", &[&store])
        .unwrap();
    let item = py.json(&json!({"key":"demo:A","project":"demo"})).unwrap();
    let proofs = py.json(&landed.proofs()).unwrap();
    let now = py.int(0).unwrap();
    let evidence: Value = view
        .method("_landing_evidence", &[&item, &proofs, &now])
        .unwrap()
        .decode_json()
        .unwrap();

    assert_eq!(evidence["go_rows"], json!([]));
    assert_eq!(
        evidence["go_bindings"],
        json!([{"pr":7,"head":landed.head,"merge_sha":landed.merge,
            "keys":["demo:A"],"reviews":["run-pass"]}])
    );
    assert_eq!(
        evidence["flags"],
        json!({"standing_authority_missing":true})
    );
}

/// Content that only the merge commit carries breaks the binding.
#[test]
fn go_binding_refuses_unreviewed_merge_bytes() {
    if child("go_binding_refuses_unreviewed_merge_bytes", None).is_none() {
        return;
    }
    for extra in [None, Some("no review saw this\n")] {
        let root = tempfile::tempdir().unwrap();
        let landed = landed(root.path(), extra);
        let stored = Stored {
            verdicts: vec![Verdict {
                source: "run-pass".into(),
                keys: Some(["demo:A".to_owned()].into()),
                base: Some(landed.base.clone()),
                head: landed.head.clone(),
                reviewers: vec!["gpt".into()],
                accepted: true,
                admitted: true,
            }],
            unread: Vec::new(),
        };
        let mut evidence = json!({
            "landings":[{"merge_sha":landed.merge,"checks":{"verified":true}}],
            "flags":{"go_row_missing":{"prs":[7]}}});
        let proofs = landed.proofs();
        annotate(
            &mut evidence,
            "demo:A",
            proofs.as_array().unwrap(),
            Some(&landed.repo),
            &stored,
        );
        let flags = &evidence["flags"];
        if extra.is_none() {
            let bound = &evidence["go_bindings"][0]["head"];
            assert_eq!(*bound, landed.head.as_str());
            assert_eq!(*flags, json!({}));
        } else {
            assert_eq!(evidence["go_bindings"], json!([]));
            assert_eq!(flags["go_integration_unverified"][0]["pr"], 7);
            assert_eq!(flags["go_row_missing"]["prs"], json!([7]));
        }
    }
}
