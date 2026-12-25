//! Match native launch scope against durable run ownership, including remote receipts.
use crate::errors::{RefusalKind, ToolError};
use pg_spawnd::{lane_guard, record_file};
use pg_worker_core::run::{record::run_dir, review_signal::is_origin_copy};
use serde_json::Value;
use std::path::Path;

/// Check run scope before placement and again while the target registers the run.
pub(crate) fn check(state: &Path, card: &Value, keys: &[String]) -> Result<(), ToolError> {
    check_scope(state, card, keys).map_err(|refusal| ToolError::Refused {
        kind: RefusalKind::Lane(refusal.code),
        message: refusal.message,
        legs: vec![],
    })
}

/// Check the reconciled run scope with the same refusal type as local lane admission.
pub(crate) fn check_scope(
    state: &Path,
    card: &Value,
    keys: &[String],
) -> Result<(), lane_guard::Refusal> {
    let wanted_ref = card["push_ref"].as_str();
    if wanted_ref.is_none() && keys.is_empty() {
        return Ok(());
    }
    let unreadable = |name| lane_guard::Refusal {
        code: "lane_unreadable",
        message: format!("lane_unreadable: cannot verify batch ownership of {name}"),
    };
    for row in crate::records::checked_runs(state).map_err(unreadable)? {
        let id = row["run_id"].as_str().expect("checked run identity");
        if !crate::native_writer_policy::writer_record(&row)
            // The origin hands off its released queue row before the target registers.
            || (row["status"] == "queued" && row["origin_receipt"] == true && row["overflow_remote"] != true)
            || pg_worker_core::run_finished(&row).map_err(|_| unreadable(id.to_owned()))?
        {
            continue;
        }
        let directory = run_dir(state, id).map_err(|_| unreadable(id.to_owned()))?;
        let held_keys = lane_guard::record_keys(&row);
        let held_ref = wanted_ref
            .map(|reference| holds_ref(&row, &directory, reference))
            .transpose()
            .map_err(|()| unreadable(format!("{id} native request")))?;
        if keys.iter().any(|key| held_keys.contains(key)) || held_ref == Some(true) {
            return Err(lane_guard::Refusal {
                code: "duplicate_batch",
                message: format!("duplicate_batch: {id}"),
            });
        }
    }
    Ok(())
}

/// Older local writers stored their proposed push ref only in the private launch request.
fn holds_ref(record: &Value, directory: &Path, reference: &str) -> Result<bool, ()> {
    if record["push_ref"] == reference || record["pushed"] == reference {
        return Ok(true);
    }
    if !record["push_ref"].is_null() || is_origin_copy(record) {
        return Ok(false);
    }
    match record_file::read_json(&directory.join("native-request.json")) {
        Ok(request)
            if request["record"]["run_id"] == record["run_id"] && request["card"].is_object() =>
        {
            Ok(request["card"]["push_ref"] == reference)
        }
        Err(record_file::ReadError::Missing) => Ok(false),
        _ => Err(()),
    }
}

/// Check a placement request which carries the card but no brief.
pub(crate) fn check_card(state: &Path, card: &Value) -> Result<(), ToolError> {
    let inherited = std::env::var("PLANGRAPH_SPAWN_ITEM").ok();
    let extra = pg_worker_core::writer_batch_input::card_keys(card, inherited.as_deref())
        .map_err(crate::placement::parameter)?;
    let keys = lane_guard::launch_keys("", &extra).map_err(crate::placement::parameter)?;
    check(state, card, &keys)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_running_writer_without_a_role_holds_its_item_and_a_review_does_not() {
        for (role, held) in [
            (json!(null), true),
            (json!("implement"), true),
            (json!("review"), false),
        ] {
            let state = tempfile::tempdir().unwrap();
            let run = state.path().join("runs/run-a");
            std::fs::create_dir_all(&run).unwrap();
            let record = json!({"run_id":"run-a","run_kind":"native-codex","role":role,
                "status":"running","item_key":"demo:A"});
            std::fs::write(run.join("record.json"), record.to_string()).unwrap();
            let answer = check_scope(state.path(), &json!({}), &["demo:A".into()]);
            let code = answer.err().map(|refusal| refusal.code);
            assert_eq!(code, held.then_some("duplicate_batch"), "{record}");
        }
    }
}
