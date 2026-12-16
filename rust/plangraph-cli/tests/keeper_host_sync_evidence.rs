#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::{json, Value};
use std::io::Write;
use std::process::Stdio;

/// Exercise the Keeper adapter against coverage with one reporting host.
fn proof(required: &str) -> Value {
    let mut command = test_python::command();
    let mut child = command
        .args([
            "-c",
            "import json, sys; from plangraph.keeper.evidence import host_sync_deploy_ref; print(json.dumps(host_sync_deploy_ref(*json.load(sys.stdin))))",
        ])
        .env("PG_KEEPER_POLICY_BIN", env!("CARGO_BIN_EXE_plangraph"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let input = json!([
        {"description": required},
        {"host-one": ["release-one", ["landed"], ["plangraph"]]},
        ["landed"],
        ["bin:plangraph"],
    ]);
    write!(child.stdin.take().unwrap(), "{input}").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn host_sync_proof_requires_every_named_host() {
    assert!(proof("Deploy-Hosts: host-two").is_null());
    assert!(proof("Deploy-Hosts: host-one, host-two").is_null());
    let covered = proof("Deploy-Hosts: host-one");
    assert_eq!(covered["hosts"], json!({"host-one": "release-one"}));
    assert_eq!(covered["binaries"], json!({"host-one": ["bin:plangraph"]}));
    assert_eq!(proof("No explicit hosts"), covered);
}
