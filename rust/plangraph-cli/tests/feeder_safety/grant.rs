//! The decision log and the installed release that a permitted live start is read from.

use super::feeder_safety_support::Feeder;
use super::test_python;
use pg_worker_core::{executable_test_support::write_private_executable, git_test_support};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

/// The working clone of the decision log; its bare origin lies beside it.
pub const LOG: &str = "log";
const LOG_ORIGIN: &str = "log-origin.git";
const LOG_FILE: &str = "docs/decisions-log.md";
/// The receipt of the release installed in the fixture home.
pub const RECEIPT: &str = ".local/state/plangraph/release-built-tree.json";

/// Run one Git command in `root` and return its trimmed output.
pub fn git(root: &Path, args: &[&str]) -> String {
    let output = git_test_support::command(root).args(args).output().unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().into()
}

/// One decision row as the log writes it: the third cell is the decision.
pub fn row(id: &str, decision: &str) -> String {
    format!("| {id} | plangraph | {decision} | operator | fixture |\n")
}

/// The commit the fixture checkout is at.
pub fn head(feeder: &Feeder) -> String {
    git(&feeder.at(""), &["rev-parse", "HEAD"])
}

/// Publish `rows` as the decision log on its origin's main.
pub fn publish(feeder: &Feeder, rows: &str) {
    let log = feeder.at(LOG);
    fs::write(
        log.join(LOG_FILE),
        format!("| id | area | decision | by | why |\n|---|---|---|---|---|\n{rows}"),
    )
    .unwrap();
    git(&log, &["add", LOG_FILE]);
    git(
        &log,
        &["commit", "-qm", "fixture decisions", "--allow-empty"],
    );
    git(&log, &["push", "-q", "origin", "HEAD:main"]);
}

/// Record the installed release as `head`, with the binary the receipt names.
pub fn install_release(feeder: &Feeder, head: &str) {
    let binary = b"#!/bin/sh\nexit 0\n";
    fs::create_dir_all(feeder.at(".local/bin")).unwrap();
    write_private_executable(feeder.at(".local/bin/plangraph"), binary);
    let digest: String = Sha256::digest(binary)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let receipt = json!({"schema":2,"build_head":head,"rust_tree":head,
        "binaries":{"plangraph":{"sha256":digest,"release_stamp":digest}}});
    fs::create_dir_all(feeder.at(RECEIPT).parent().unwrap()).unwrap();
    feeder.write(RECEIPT, receipt.to_string());
}

/// The state a person leaves behind to permit live starts: the release is installed and
/// decision D-7711 names this computer and that commit.
pub fn permit(feeder: &Feeder, host: &str) {
    let home = feeder.at("");
    git(&home, &["init", "-q", "--bare", LOG_ORIGIN]);
    let origin = feeder.at(LOG_ORIGIN);
    git(&home, &["clone", "-q", origin.to_str().unwrap(), LOG]);
    fs::create_dir_all(feeder.at(LOG).join("docs")).unwrap();
    let head = head(feeder);
    let grant = format!("Live starts. Feeder-Live: {host} {head}");
    publish(feeder, &row("D-7711", &grant));
    install_release(feeder, &head);
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    feeder.write(
        "fixture.env",
        format!(
            "PLANGRAPH_BASE_DECISIONS_FILE={}\nPG_KEEPER_PYTHON={}\nPYTHONPATH={}\n",
            feeder.at(LOG).join(LOG_FILE).display(),
            test_python::command().get_program().to_str().unwrap(),
            repository.join("src").display(),
        ),
    );
}
