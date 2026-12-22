//! The refresh and repair commands against a Keeper that keeps the production ledger.
use super::spec_gate_support;
use std::{fs, path::Path, process::Command};

/// A `plangraph spec` invocation with an isolated configuration.
fn spec_command(repo: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command
        .current_dir(repo)
        .env("PLANGRAPH_ENV_FILE", repo.join("isolated.env"))
        .args(["spec"])
        .args(args);
    command
}

/// A Keeper that judges lease and receipt requests with the production ledger over `origin`.
fn refresh_keeper(origin: std::path::PathBuf) -> String {
    use plangraph_cli::keeper_policy::project_spec_gate::store::{self, MemLedger};
    use plangraph_cli::keeper_policy::project_spec_gate::Tree;
    use serde_json::{json, Value};

    let ledger = std::sync::Mutex::new(MemLedger::default());
    spec_gate_support::keeper(move |body: Value| {
        let ledger = ledger.lock().unwrap();
        let keys: Vec<String> = serde_json::from_value(body["keys"].clone()).unwrap_or_default();
        let run = body["run"].as_str().unwrap_or("run-1").to_owned();
        match body["op"].as_str().unwrap() {
            "reserve" => store::reserve(&*ledger, &keys, &run, 10.0).map(|r| json!(r)),
            "lease" => store::lease(&*ledger, &keys[0], "worker", &run, 10.0)
                .map(|paths| json!({ "paths": paths })),
            "receipt" => {
                let receipt = serde_json::from_value(body["receipt"].clone()).unwrap();
                let tree = Tree::read(&origin, "main").unwrap();
                store::receipt(&*ledger, &tree, &receipt, "worker", 10.0).map(|()| json!({}))
            }
            _ => store::release(&*ledger, &run, None).map(|()| json!({})),
        }
    })
}

/// Refresh five packets from a depth-one clone, then repair and land what was receipted.
pub fn repairs_from_a_shallow_checkout() {
    use plangraph_cli::keeper_policy::project_spec_gate::evaluate;
    use serde_json::Value;

    let origin = spec_gate_support::Repo::new();
    origin.spec("MOVED", &["src/moved.rs"]);
    origin.spec("OLD", &["src/old.rs"]);
    origin.spec("LOST", &["src/lost.rs"]);
    origin.spec("FINE", &["src/fine.rs"]);
    // OLD has its design only; LOST has neither a base line nor its declared file.
    origin.git(&["rm", "-q", "docs/specs/OLD.tree.tsv", "src/lost.rs"]);
    origin.write("docs/specs/OLD.md", "# OLD\n\nDesign of OLD.\n");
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

    let output = spec_command(clone.path(), &["refresh", "--batch"])
        .arg(&batch)
        .env("PG_URL", refresh_keeper(origin.path().to_owned()))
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

    // A writer renders the same bytes from the receipted tip in its own checkout.
    let worktree = tempfile::tempdir().unwrap();
    assert!(Command::new("git")
        .args(["clone", "-q"])
        .arg(origin.path())
        .arg(worktree.path())
        .status()
        .unwrap()
        .success());
    let tip = report["tip"].as_str().unwrap();
    for _ in 0..2 {
        let repaired = spec_command(worktree.path(), &["repair", "--ref", tip])
            .args(["plangraph:MOVED", "plangraph:OLD"])
            .output()
            .unwrap();
        assert!(repaired.status.success(), "{repaired:?}");
    }
    for row in report["results"].as_array().unwrap() {
        for file in row["patch"].as_array().into_iter().flatten() {
            let path = worktree.path().join(file["path"].as_str().unwrap());
            assert_eq!(fs::read_to_string(path).unwrap(), file["content"]);
        }
    }

    // The patch keeps the design text and becomes current once it lands.
    for row in report["results"].as_array().unwrap() {
        for file in row["patch"].as_array().into_iter().flatten() {
            assert_eq!(file["applied"], true, "{report}");
            origin.write(
                file["path"].as_str().unwrap(),
                file["content"].as_str().unwrap(),
            );
        }
    }
    origin.commit("land the refreshed packets");
    let tree = origin.tree();
    for id in ["MOVED", "OLD"] {
        assert_eq!(evaluate(&tree, id).code, None, "{id}: {report}");
        assert!(tree
            .text(&format!("docs/specs/{id}.md"))
            .unwrap()
            .contains(&format!("Design of {id}.")));
    }
    assert_eq!(evaluate(&tree, "LOST").code, Some("spec_stale"));
}
