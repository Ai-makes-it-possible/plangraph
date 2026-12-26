use super::{read, write, ChainRecord, Step};
use serde_json::json;
use tempfile::tempdir;

/// A complete launcher receipt with no claim credential.
fn admission() -> serde_json::Value {
    json!({
        "schema": 1, "attempt": 1, "batch_id": "pick-fixture",
        "writer_run_id": "run-fixture", "repository": "example/sample",
        "items": [{"key":"sample:BUILD","revision":1}],
        "time": "2026-12-26T10:00:00Z", "state": "done",
        "claimant": "fixture-writer", "epochs": {"sample:BUILD": 1},
        "computer": "fixture-node", "branch": "batch/fixture",
        "base": "0123456789012345678901234567890123456789",
    })
}

#[test]
fn chain_rejects_unreadable_receipts() {
    for field in ["schema", "items", "time", "epochs", "attempt"] {
        let mut value = admission();
        value.as_object_mut().unwrap().remove(field);
        assert!(
            ChainRecord::decode(Step::Admission, value).is_err(),
            "{field}"
        );
    }
    let mut value = admission();
    value["schema"] = json!(2);
    assert!(ChainRecord::decode(Step::Admission, value).is_err());
    let mut value = admission();
    value["state"] = json!("waiting");
    assert!(ChainRecord::decode(Step::Admission, value).is_err());
}

#[test]
fn chain_replay_is_a_noop_and_replacement_needs_the_next_attempt() {
    let state = tempdir().unwrap();
    let folder = state.path().join("runs/run-fixture");
    let record = ChainRecord::decode(Step::Admission, admission()).unwrap();
    assert!(write(&folder, Step::Admission, &record).unwrap());
    assert!(!write(&folder, Step::Admission, &record).unwrap());
    let mut changed = admission();
    changed["computer"] = json!("fixture-other");
    let change = ChainRecord::decode(Step::Admission, changed.clone()).unwrap();
    assert!(write(&folder, Step::Admission, &change).is_err());
    assert_eq!(read(&folder, Step::Admission).unwrap(), record);
    changed["attempt"] = json!(2);
    let change = ChainRecord::decode(Step::Admission, changed).unwrap();
    assert!(write(&folder, Step::Admission, &change).unwrap());
    assert_eq!(read(&folder, Step::Admission).unwrap(), change);
}

#[cfg(unix)]
#[test]
fn chain_rejects_linked_files_and_directories() {
    let state = tempdir().unwrap();
    let folder = state.path().join("run-fixture");
    let other = state.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(other.join("admission.json"), admission().to_string()).unwrap();
    std::os::unix::fs::symlink(&other, folder.join("chain")).unwrap();
    assert!(read(&folder, Step::Admission).is_err());
    let record = ChainRecord::decode(Step::Admission, admission()).unwrap();
    assert!(write(&folder, Step::Admission, &record).is_err());
    std::fs::remove_file(folder.join("chain")).unwrap();
    std::fs::create_dir(folder.join("chain")).unwrap();
    std::os::unix::fs::symlink(
        other.join("admission.json"),
        folder.join("chain/admission.json"),
    )
    .unwrap();
    assert!(read(&folder, Step::Admission).is_err());
    assert!(write(&folder, Step::Admission, &record).is_err());
}

#[test]
fn a_mirror_needs_current_authenticated_bytes_and_cannot_supply_controller_outcome() {
    use sha2::{Digest, Sha256};
    let root = tempdir().unwrap();
    let folder = root.path().join("run-fixture");
    let record = ChainRecord::decode(Step::Admission, admission()).unwrap();
    write(&folder, Step::Admission, &record).unwrap();
    let bytes = std::fs::read(folder.join("chain/admission.json")).unwrap();
    let digest = format!("{:x}", Sha256::digest(bytes));
    assert_eq!(
        super::read_fetched(&folder, Step::Admission, &digest).unwrap(),
        record
    );
    assert!(super::read_fetched(&folder, Step::Admission, "wrong digest").is_err());

    let mut outcome = admission();
    outcome["missing_goals"] = json!([]);
    outcome["proofs"] = json!({});
    let record = ChainRecord::decode(Step::Outcome, outcome).unwrap();
    write(&folder, Step::Outcome, &record).unwrap();
    let bytes = std::fs::read(folder.join("chain/outcome.json")).unwrap();
    let digest = format!("{:x}", Sha256::digest(bytes));
    assert!(super::read_fetched(&folder, Step::Outcome, &digest).is_err());
}
