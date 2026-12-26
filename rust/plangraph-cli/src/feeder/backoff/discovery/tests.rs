//! Which snapshot query the feeder's reads send.
use super::*;
use crate::feeder::adapters::Env;
use serde_json::{json, Value};
use std::cell::RefCell;

#[derive(Default)]
struct Asked(RefCell<Vec<String>>);

impl Transport for Asked {
    fn call(&self, verb: &str, _body: Option<Value>) -> Result<Value, String> {
        self.0.borrow_mut().push(verb.into());
        Ok(json!({"items":[{"key":"demo:A","state":"in_review"}]}))
    }
}

#[test]
fn the_ready_review_count_reads_a_bounded_age_snapshot() {
    let keeper = Asked::default();
    assert_eq!(ready_reviews(Some(&keeper), &[], None), 1);
    assert_eq!(*keeper.0.borrow(), [DISCOVERY_SNAPSHOT]);
    assert_eq!(ready_reviews(None, &[], None), 0);
}

fn granted(state: &Path, outcome: Value) {
    let record = json!({"attempt":"a1", "members":{"demo:A":1}, "status":null, "run_id":null,
        "dispatch":"granted", "outcome":outcome});
    std::fs::write(state.join("attempt-a1.json"), record.to_string()).unwrap();
}

#[test]
fn the_inventory_read_is_strict_only_while_a_reconcile_may_release_a_claim() {
    let state = tempfile::tempdir().unwrap();
    assert_eq!(inventory_query(state.path(), false), DISCOVERY_SNAPSHOT);
    granted(state.path(), Value::Null);
    assert_eq!(inventory_query(state.path(), false), "snapshot?fmt=json");
    assert_eq!(inventory_query(state.path(), true), DISCOVERY_SNAPSHOT);
    granted(state.path(), json!("success"));
    assert_eq!(inventory_query(state.path(), false), DISCOVERY_SNAPSHOT);
}

/// The production inventory read, with the spawner and the Keeper's transport stubbed.
#[cfg(unix)]
#[test]
fn the_runs_read_uses_a_bounded_age_snapshot() {
    use pg_worker_core::executable_test_support::write_private_executable;

    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name);
    write_private_executable(
        at("curl"),
        r#"#!/bin/sh
for arg do
  case "$arg" in http://fixture.invalid/v1/*) printf '%s\n' "${arg#*/v1/}" >> "$FIXTURE/asked" ;; esac
done
printf '{"items":[]}\n200'
"#,
    );
    write_private_executable(at("python3"), "#!/bin/sh\nprintf '{\"runs\":[]}'\n");
    std::fs::write(at("token"), "fixture-token").unwrap();
    let env = Env::from([
        ("PATH".into(), dir.path().display().to_string()),
        ("FIXTURE".into(), dir.path().display().to_string()),
        ("PG_URL".into(), "http://fixture.invalid".into()),
        ("PG_TOKEN_FILE".into(), at("token").display().to_string()),
    ]);
    crate::feeder::sources::runs(&env, dir.path(), dir.path(), dir.path(), false, false, None)
        .unwrap();
    let asked = std::fs::read_to_string(at("asked")).unwrap();
    assert!(
        asked.lines().any(|query| query == DISCOVERY_SNAPSHOT),
        "{asked}"
    );
    assert!(
        !asked.lines().any(|query| query == "snapshot?fmt=json"),
        "{asked}"
    );
}
