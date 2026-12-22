//! The refresh and repair commands against a Keeper that keeps the production ledger.
use super::{spec_command, spec_gate_support};
use plangraph_cli::keeper_policy::project_spec_gate::store::{self, Ledger as _, MemLedger};
use plangraph_cli::keeper_policy::project_spec_gate::{evaluate, Tree};
use serde_json::{json, Value};
use std::{
    fs,
    process::Command,
    sync::{Arc, Mutex},
};

/// A Keeper that judges lease and receipt requests with the production ledger over `origin`.
fn refresh_keeper(origin: std::path::PathBuf, ledger: Arc<Mutex<MemLedger>>) -> String {
    spec_gate_support::keeper(move |body: Value| {
        let ledger = ledger.lock().unwrap();
        let keys: Vec<String> = serde_json::from_value(body["keys"].clone()).unwrap_or_default();
        let run = body["run"].as_str().unwrap_or("run-1").to_owned();
        match body["op"].as_str().unwrap() {
            "reserve" => {
                store::reserve(&*ledger, &keys, &run, "worker", 10.0).map(|answer| json!(answer))
            }
            "lease" => store::lease(&*ledger, &keys[0], "worker", &run, 10.0)
                .map(|paths| json!({ "paths": paths })),
            "receipt" => {
                let receipt: store::Receipt =
                    serde_json::from_value(body["receipt"].clone()).unwrap();
                let tree = Tree::read(&origin, "main").unwrap();
                let verified = store::verify(&tree, &receipt.tip, &receipt.key);
                let verified = verified.as_ref().map_err(String::as_str);
                store::receipt(&*ledger, &tree, verified, &receipt, "worker", 10.0)
                    .map(|()| json!({}))
            }
            "release" => store::release(&*ledger, &run, "worker", 10.0).map(|()| json!({})),
            other => Err(format!("unexpected request {other}")),
        }
    })
}

/// Refresh five packets from a depth-one clone, then repair and land what was receipted.
pub fn repairs_from_a_shallow_checkout() {
    let origin = spec_gate_support::Repo::new();
    origin.spec("MOVED", &["src/moved.rs"]);
    origin.spec("OLD", &["src/old.rs"]);
    origin.spec("LOST", &["src/lost.rs"]);
    origin.spec("FINE", &["src/fine.rs"]);
    // OLD has its design only; LOST has neither a base line nor its declared file.
    origin.git(&["rm", "-q", "docs/specs/OLD.tree.tsv", "src/lost.rs"]);
    // The rebuilt rows have to link the entry point this design names.
    origin.write(
        "docs/specs/OLD.md",
        "# OLD\n\n- E2. Run the command.\n\
         | B1 | E2 | works | judged: reason / pass / proof |\n\nDesign of OLD.\n",
    );
    origin.write("docs/specs/LOST.md", "# LOST\n\nDesign of LOST.\n");
    origin.write("src/moved.rs", "changed");
    origin.commit("age the packets");

    let clone = tempfile::tempdir().unwrap();
    let source = format!("file://{}", origin.path().display());
    assert!(Command::new("git")
        .args(["clone", "-q", "--depth", "1", &source])
        .arg(clone.path())
        .status()
        .unwrap()
        .success());
    let outside = tempfile::tempdir().unwrap();
    let batch = outside.path().join("batch.json");
    let keys = ["MOVED", "OLD", "LOST", "FINE", "NONE"].map(|id| format!("plangraph:{id}"));
    fs::write(&batch, serde_json::json!({ "keys": keys }).to_string()).unwrap();
    let token = outside.path().join("token");
    fs::write(&token, "fixture-token\n").unwrap();

    let ledger = Arc::new(Mutex::new(MemLedger::default()));
    let output = spec_command(clone.path(), &["refresh", "--batch"])
        .arg(&batch)
        .env(
            "PG_URL",
            refresh_keeper(origin.path().to_owned(), ledger.clone()),
        )
        .env("PG_TOKEN_FILE", &token)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let statuses: Vec<&str> = report["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["status"].as_str().unwrap())
        .collect();
    assert_eq!(
        statuses,
        [
            "receipt",
            "receipt",
            "changed_design",
            "current",
            "needs_spec"
        ],
        "{report}"
    );
    assert!(report["elapsed_ms"].is_u64());
    let tip = report["tip"].as_str().unwrap();
    // Both repaired packets are confirmed at the pinned tip, and nothing else is.
    let confirmed = ledger.lock().unwrap().list("confirmation").unwrap();
    let confirmed: Vec<(&str, &Value)> = confirmed
        .iter()
        .map(|(key, row)| (key.as_str(), &row["tip"]))
        .collect();
    assert_eq!(
        confirmed,
        [
            ("plangraph:MOVED", &report["tip"]),
            ("plangraph:OLD", &report["tip"])
        ]
    );

    // A writer renders the same bytes from the receipted tip in its own checkout.
    let worktree = tempfile::tempdir().unwrap();
    assert!(Command::new("git")
        .args(["clone", "-q"])
        .arg(origin.path())
        .arg(worktree.path())
        .status()
        .unwrap()
        .success());
    for _ in 0..2 {
        let repaired = spec_command(worktree.path(), &["repair", "--ref", tip])
            .args(["plangraph:MOVED", "plangraph:OLD"])
            .output()
            .unwrap();
        assert!(repaired.status.success(), "{repaired:?}");
    }
    // The repaired checkout carries the reported bytes; the design lands from its files.
    let mut patched = 0;
    for row in report["results"].as_array().unwrap() {
        for file in row["patch"].as_array().into_iter().flatten() {
            let name = file["path"].as_str().unwrap();
            let repaired = fs::read_to_string(worktree.path().join(name)).unwrap();
            assert_eq!(repaired, file["content"], "{name}");
            // The refresh ran in the depth-one clone, which holds the same bytes.
            assert_eq!(file["applied"], true, "{report}");
            let applied = fs::read_to_string(clone.path().join(name)).unwrap();
            assert_eq!(applied, repaired, "{name}");
            origin.write(name, &applied);
            patched += 1;
        }
    }
    assert_eq!(patched, 6);
    origin.commit("land the refreshed packets");
    let tree = origin.tree();
    for id in ["MOVED", "OLD"] {
        assert_eq!(evaluate(&tree, id).code, None, "{id}: {report}");
        assert!(tree
            .text(&format!("docs/specs/{id}.md"))
            .unwrap()
            .unwrap()
            .contains(&format!("Design of {id}.")));
    }
    assert_eq!(evaluate(&tree, "LOST").code, Some("spec_stale"));
}
