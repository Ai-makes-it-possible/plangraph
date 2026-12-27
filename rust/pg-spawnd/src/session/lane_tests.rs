use super::{external_run, tests::launch_git};
use serde_json::{json, Value};
use std::path::Path;

/// The stored batch admission determines whether the listed session holds a writer place.
#[test]
fn admitted_fleet_launch_uses_one_writer_place_for_reader_suffixes() {
    use super::arguments::Arguments;
    use pg_worker_core::run::record::{counts_against_writer_cap, new_run_id, run_dir};

    for suffix in ["review", "research"] {
        for batch in [false, true] {
            let state = tempfile::tempdir().unwrap();
            let name = format!("fixture-{suffix}-0001");
            let args = Arguments::parse(
                [name.as_str(), "work", "model", "effort", "prompt"]
                    .map(str::to_owned)
                    .into(),
            )
            .unwrap();
            let id = new_run_id();
            let admitted = if batch {
                json!({"admitted_base":"fixture-base","item_keys":["demo:ONE","demo:TWO"]})
            } else {
                json!({})
            };
            let run = external_run::register(
                state.path().to_owned(),
                &args,
                &json!("demo:LABEL"),
                &name,
                "fixture",
                &admitted,
                &id,
            )
            .unwrap();
            assert_eq!(run.is_admitted_batch(), batch);
            assert_eq!(
                run.admitted_item_keys(),
                batch.then_some(&admitted["item_keys"])
            );
            let path = run_dir(state.path(), &id).unwrap().join("record.json");
            let row = crate::record_file::read_json(&path).unwrap();
            assert_eq!(row["run_id"], id);
            assert_eq!(row["role"], if batch { "implement" } else { suffix });
            assert_eq!(counts_against_writer_cap(&row), batch);
            if batch {
                assert_eq!(row["item_key"], "demo:ONE");
                assert_eq!(row["item_keys"], admitted["item_keys"]);
            }
        }
    }
}

#[test]
fn writer_brief_checks_host_lanes_and_requires_an_explicit_keeper_lane_override() {
    let fixture = tempfile::tempdir().unwrap();
    let cwd = fixture.path();
    launch_git(cwd, &["init", "-q"]);
    launch_git(cwd, &["commit", "--allow-empty", "-qm", "fixture"]);
    let (header, body) = include_str!("../../tests/fixtures/batch-writer-input.txt")
        .split_once('\n')
        .unwrap();
    let mut input: Value = serde_json::from_str(body).unwrap();
    input["run"]["base"] = json!("HEAD");
    let prompt = cwd.join("prompt");
    let state = cwd.join("state");
    let holder = state.join("runs/run-holder");
    std::fs::create_dir_all(&holder).unwrap();
    let record_path = holder.join("record.json");
    let live_writer = r#"{"status":"running","role":"implement","item_key":"demo:FIXTURE","fleet_session_name":"writer-fixture"}"#;
    std::fs::write(&record_path, live_writer).unwrap();
    let check = |repo: &Path, keys: &[String], reason: Option<&str>| {
        crate::lane_launch::check_writer_lanes(
            &state,
            Some(repo),
            None,
            keys,
            reason,
            |_, _, reason| {
                if reason == Some("approved parallel repair") {
                    return Ok(true);
                }
                Err(crate::lane_guard::Refusal {
                    code: "lane_collision",
                    message: "lane_collision: demo:FIXTURE is held by live lane lane/keeper".into(),
                })
            },
        )
        .map_err(|error| std::io::Error::other(error.message))
    };
    let fresh = |input: &Value| {
        std::fs::write(&prompt, format!("{header}\n{input}")).unwrap();
        external_run::fresh_prompt_with(&prompt, cwd, check)
    };
    let error = fresh(&input).unwrap_err().to_string();
    assert!(error.contains("demo:FIXTURE is held by live lane writer-fixture"));
    std::fs::remove_file(&record_path).unwrap();
    let error = fresh(&input).unwrap_err().to_string();
    assert!(error.contains("demo:FIXTURE is held by live lane lane/keeper"));
    input["lane_override"] = json!("  ");
    let error = fresh(&input).unwrap_err().to_string();
    assert!(error.contains("requires a nonblank single-line reason"));
    input["lane_override"] = json!("approved parallel repair");
    let (_, mut fields) = fresh(&input).unwrap();
    assert_eq!(fields["lane_override"], "approved parallel repair");
    external_run::recheck_with(cwd, &mut fields, check).unwrap();
    std::fs::write(&record_path, live_writer).unwrap();
    let error = external_run::recheck_with(cwd, &mut fields, check)
        .unwrap_err()
        .to_string();
    assert!(error.contains("demo:FIXTURE is held by live lane writer-fixture"));
}

/// A reason nobody needed is no override; the recheck's answer is what the record keeps.
#[test]
fn writer_lane_collision_unused_reason_does_not_appear_as_applied() {
    let fixture = tempfile::tempdir().unwrap();
    let cwd = fixture.path();
    launch_git(cwd, &["init", "-q"]);
    launch_git(cwd, &["commit", "--allow-empty", "-qm", "fixture"]);
    let (header, body) = include_str!("../../tests/fixtures/batch-writer-input.txt")
        .split_once('\n')
        .unwrap();
    let mut input: Value = serde_json::from_str(body).unwrap();
    input["run"]["base"] = json!("HEAD");
    input["lane_override"] = json!("approved parallel repair");
    let prompt = cwd.join("prompt");
    std::fs::write(&prompt, format!("{header}\n{input}")).unwrap();
    let (_, mut fields) =
        external_run::fresh_prompt_with(&prompt, cwd, |_, _, _| Ok(None)).unwrap();
    assert_eq!(fields["lane_override"], Value::Null);
    // A collision that appears before the start is overridden by the same reason.
    external_run::recheck_with(cwd, &mut fields, |_, _, reason| {
        Ok(reason.map(str::to_owned))
    })
    .unwrap();
    assert_eq!(fields["lane_override"], "approved parallel repair");
    // One that went away again leaves no receipt behind.
    external_run::recheck_with(cwd, &mut fields, |_, _, reason| {
        assert_eq!(reason, Some("approved parallel repair"));
        Ok(None)
    })
    .unwrap();
    assert_eq!(fields["lane_override"], Value::Null);
}

/// The fleet launch claims right before it starts: a held key stops it, a failed start frees
/// its keys, and only a needed override is recorded.
#[test]
fn fleet_launch_claims_before_it_starts_and_releases_when_it_does_not() {
    use crate::lane_claim::{Call, Verb};
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let keeper = |held: bool| -> Option<Call> {
        let log = log.clone();
        Some(std::sync::Arc::new(move |verb| {
            Ok(match verb {
                Verb::Claim(_) if held => json!({"error":"conflict","msg":"already claimed"}),
                Verb::Claim(key) => {
                    log.lock().unwrap().push(format!("claim {key}"));
                    json!({"epoch":4})
                }
                Verb::Show(_) => json!({"state":"claimed","epoch":2,"claimed_by":"fixture-b"}),
                Verb::Release(key, epoch) => {
                    log.lock().unwrap().push(format!("release {key} {epoch}"));
                    json!({})
                }
            })
        }))
    };
    let mut admitted = json!({"item_keys":["demo:K"],"lane_override":null});
    let error = external_run::claim(keeper(true), &mut admitted).unwrap_err();
    assert!(error.to_string().contains("claim of fixture-b"), "{error}");
    drop(external_run::claim(keeper(false), &mut admitted).unwrap());
    assert_eq!(*log.lock().unwrap(), ["claim demo:K", "release demo:K 4"]);
    assert_eq!(admitted["lane_override"], Value::Null);
    admitted["lane_override_reason"] = json!("approved parallel repair");
    external_run::claim(keeper(true), &mut admitted).unwrap();
    assert_eq!(admitted["lane_override"], "approved parallel repair");
}
