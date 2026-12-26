//! Convert a joined split review to the native writer's verdict and findings.
use crate::native_review_verdict::TESTS_UNAVAILABLE;
use pg_worker_core::review_split::{
    compact_receipt, validate_review_join, PartVote, ReviewManifest, SeatVerdict,
};
use pg_worker_core::review_text::{completed_seat, completed_seat_verdict, record_answer};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path};

/// Verify the family matrix, preserving the normal native writer evidence fields.
pub(crate) fn verdict(
    state: &Path,
    group: &Value,
    head: &str,
    writers: &[String],
) -> Result<Value, String> {
    let mut hydrated = group.clone();
    if let Some(rows) = hydrated["seats"].as_array_mut() {
        for seat in rows {
            crate::result_owner::hydrate_join(state, seat);
        }
    }
    let group = &hydrated;
    let joined = validate_review_join(group, head, writers)?;
    let mut seats = Vec::new();
    let mut missing = Vec::new();
    let mut seen = BTreeSet::new();
    let mut merged = Vec::new();
    for record in group["seats"].as_array().into_iter().flatten() {
        let answer = record_answer(record).unwrap_or_default();
        if completed_seat_verdict(record, &answer).is_none() {
            missing.push((record, answer));
            continue;
        }
        let paths = read_scope(group, record)?;
        let mut seat = super::review::scoped_review_answer_verdict(
            record,
            crate::review_artifacts::with_sandbox_test_status(record, answer),
            record["head_sha"]
                .as_str()
                .ok_or("split seat head missing")?,
            &paths,
            record["chosen_leg"]["id"].as_str(),
        )?;
        let text = seat["text"].as_str().unwrap_or("");
        let retained = text
            .lines()
            .filter(|line| {
                crate::pre_review::finding_description(line).is_none()
                    || seen.insert((*line).trim().to_owned())
            })
            .collect::<Vec<_>>()
            .join("\n");
        merged.push(format!(
            "Review seat {} ({})\n{retained}",
            seat["run_id"], seat["leg"]
        ));
        seat["served_family"] = record["served_family"].clone();
        seat["served_model"] = record["served_model"].clone();
        seat["witness_kind"] = record["witness_kind"].clone();
        seats.push(seat);
    }
    let review = match joined {
        SeatVerdict::RequestChanges => "REQUEST_CHANGES",
        SeatVerdict::Pass if seats.iter().all(|seat| seat["verdict"] == "ACCEPT") => "ACCEPT",
        _ => "no_verdict",
    };
    let mut result = seats
        .iter()
        .find(|seat| seat["run_id"] == group["receipt_run_id"])
        .or_else(|| seats.first())
        .cloned()
        .unwrap_or_else(|| json!({}));
    if let Some(stopped) = group["stopped"].as_str() {
        result["reason"] = json!(stopped);
    } else if group["verdict"] == "NOREVIEW" {
        result["reason"] = json!("NOREVIEW");
    }
    if review == "no_verdict" && group["stopped"].is_null() && !missing.is_empty() {
        let manifest: ReviewManifest =
            serde_json::from_value(group["manifest"].clone()).map_err(|error| error.to_string())?;
        let digest = manifest.digest();
        seats.extend(
            missing
                .into_iter()
                .map(|(record, answer)| missing_seat(group, &manifest, &digest, record, answer)),
        );
    }
    result["head"] = json!(head);
    result["verdict"] = json!(review);
    result["status"] = json!(if review == "no_verdict" {
        "no_verdict"
    } else {
        "completed"
    });
    result["seat_group"] = group["seat_group"].clone();
    result["seat_run_ids"] = json!(seats.iter().map(|seat| &seat["run_id"]).collect::<Vec<_>>());
    result["tested"] = json!(!seats.is_empty() && seats.iter().all(|seat| seat["tested"] == true));
    result["seats"] = json!(seats);
    result["review_parts_receipt"] = compact_receipt(group);
    result["text"] = json!(format!(
        "{}\n\nHEAD: {head}\nVERDICT: {review}\n",
        merged.join("\n\n")
    ));
    if review != "ACCEPT" {
        result.as_object_mut().unwrap().remove("accepted_at");
    }
    Ok(result)
}

/// Preserve a missing seat for retry decisions without admitting it to the vote matrix.
fn missing_seat(
    group: &Value,
    manifest: &ReviewManifest,
    digest: &str,
    record: &Value,
    answer: String,
) -> Value {
    let weak = json!({"run_id":record["run_id"],"verdict":"no_verdict","reason":"split seat has no usable verdict"});
    let bound_gap = record["role"] == "review"
        && record["verdict"] == "no_verdict"
        && record["reason"] == TESTS_UNAVAILABLE
        && completed_seat(record)
        && PartVote::from_record(record, "", SeatVerdict::Fail)
            .is_some_and(|scope| scope.matches_scope(manifest, digest));
    if !bound_gap {
        return weak;
    }
    let Ok(paths) = read_scope(group, record) else {
        return weak;
    };
    super::review::scoped_review_answer_verdict(
        record,
        answer,
        &manifest.head,
        &paths,
        record["chosen_leg"]["id"].as_str(),
    )
    .unwrap_or(weak)
}

/// The changed files a seat's `FILES READ:` line may name: those of its part, and of the whole
/// change for an integration scope that lists none.
fn read_scope(group: &Value, record: &Value) -> Result<Vec<String>, String> {
    let paths: Vec<String> = serde_json::from_value(record["review_group"]["paths"].clone())
        .map_err(|_| "split seat paths are invalid")?;
    if !paths.is_empty() {
        return Ok(paths);
    }
    Ok(group["manifest"]["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part["paths"].as_array())
        .flatten()
        .filter_map(|path| path.as_str().map(str::to_owned))
        .collect())
}

#[cfg(test)]
mod tests {
    use pg_worker_core::review_split::ReviewManifest;
    use serde_json::json;

    /// A part without files leaves its seat the files of the change, not any file.
    #[test]
    fn a_scope_without_files_reads_the_changed_files_of_the_change() {
        let group =
            json!({"manifest":{"parts":[{"paths":["a.rs"]},{"paths":["b.rs"]},{"paths":[]}]}});
        let seat = |paths| json!({"review_group":{"paths":paths}});
        assert_eq!(
            super::read_scope(&group, &seat(json!(["b.rs"]))).unwrap(),
            ["b.rs"]
        );
        assert_eq!(
            super::read_scope(&group, &seat(json!([]))).unwrap(),
            ["a.rs", "b.rs"]
        );
    }

    /// Both mixed verdicts and all-gap split reviews preserve an exact-scope test refusal.
    #[test]
    fn split_review_retains_test_gap_seats() {
        let dir = tempfile::tempdir().unwrap();
        let head = "a".repeat(40);
        let manifest: ReviewManifest = serde_json::from_value(json!({
            "base":"base","head":head,"parts":[
                {"paths":["a.rs"],"hunks":[],"changed_lines":1,"file_count":1,"digest":"patch"},
                {"name":"integration","paths":[],"hunks":[],"changed_lines":0,"file_count":0,"digest":"join"}
            ]
        })).unwrap();
        let digest = manifest.digest();
        let seat = |index, family, leg, gap| {
            json!({
                "status":"completed","role":"review","exit_code":0,"host":"fixture-worker",
                "run_id":format!("run-{index:032x}"),"head_sha":head,"chosen_leg":{"id":leg,"family":family},
                "served_model":format!("{family}-reviewer"),"served_family":family,"witness_kind":"response-side-gateway-call-log",
                "review_group":{"head":head,"manifest_digest":digest,"patch_digest":"patch","paths":["a.rs"],"index":1},
                "stdout_tail":format!("HEAD: {head}\nFILES READ: a.rs\nTEST-GAMING: no\nVERDICT: ACCEPT"),
                "verdict":if gap {"no_verdict"} else {"pass"},
                "reason":if gap {"review_tests_unavailable"} else {""}
            })
        };
        for all_gaps in [false, true] {
            let group = json!({
                "manifest":manifest,"manifest_digest":digest,
                "verdict":if all_gaps {"NOREVIEW"} else {"FAIL"},
                "seats":[seat(1,"muse","opencode-go-muse-ember",all_gaps),
                         seat(2,"subq","opencode-go-subq-savant",true)]
            });
            let result = crate::native_writer_host::review_group::verdict(
                dir.path(),
                &group,
                &head,
                &[],
                &[],
                None,
            )
            .unwrap();
            assert_eq!(result["verdict"], "no_verdict", "{result}");
            assert_eq!(
                result["seats"][1]["reason"], "review_tests_unavailable",
                "{result}"
            );
            assert!(crate::native_review_verdict::missing_driver_tests(&result));
            let mut stale = group;
            stale["seats"][1]["review_group"]["head"] = json!("stale-head");
            let result = crate::native_writer_host::review_group::verdict(
                dir.path(),
                &stale,
                &head,
                &[],
                &[],
                None,
            )
            .unwrap();
            assert!(
                !crate::native_review_verdict::missing_driver_tests(&result),
                "{result}"
            );
        }
    }
}
