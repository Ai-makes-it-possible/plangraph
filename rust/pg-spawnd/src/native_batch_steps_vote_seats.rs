//! Project the review step's observed seats and their checked serving evidence.
use pg_worker_core::{
    review_split::unquoted_lines,
    review_text::{finding_head, stated_identity},
    run::{
        chain_record::{vote_coverage, Seat, Vote, Witness},
        record::valid_run_id,
    },
};
use serde_json::Value;
use std::collections::BTreeSet;

pub(super) fn run_id(value: &Value) -> Option<&str> {
    value.as_str().filter(|id| valid_run_id(id))
}

pub(super) fn collect(vote: &mut Vote, result: &Value) {
    let rows = result["seats"]
        .as_array()
        .map_or(std::slice::from_ref(result), Vec::as_slice);
    let mut seen = BTreeSet::new();
    for row in rows {
        let (Some(id), Some(head)) = (run_id(&row["run_id"]), row["head"].as_str()) else {
            continue;
        };
        let reuse = serde_json::from_value(row["vote_reuse"].clone()).ok();
        if (head != vote.head && reuse.is_none()) || !seen.insert(id) {
            continue;
        }
        let checked = &row["checked_seat"];
        let part = serde_json::from_value(checked["part"].clone()).ok();
        let base = if part.is_some() || reuse.is_some() {
            "base"
        } else {
            "diff_base"
        };
        let mut seat = Seat {
            computer: stated_identity(&row["host"])
                .unwrap_or("unwitnessed")
                .into(),
            run_id: id.into(),
            served_family: "unwitnessed".into(),
            served_model: "unwitnessed".into(),
            from: vote.basis[base].as_str().unwrap_or_default().into(),
            through: head.into(),
            verdict: "unwitnessed".into(),
            part,
            reuse,
            ..Seat::default()
        };
        if let Some(witness) = checked_seat(&mut seat, checked, row) {
            vote.witnesses.insert(id.into(), witness);
        }
        vote.seats.push(seat);
    }
}

fn checked_seat(seat: &mut Seat, checked: &Value, row: &Value) -> Option<Witness> {
    let proof = &checked["witness"];
    let witness = Witness::from_source(&proof["kind"])?;
    let family = stated_identity(&proof["family"])?;
    let model = stated_identity(&proof["model"])?;
    let verdict = match checked["verdict"].as_str()? {
        "PASS" => "ACCEPT",
        "REQUEST_CHANGES" | "FAIL" => "REQUEST_CHANGES",
        _ => return None,
    };
    seat.from = checked["base"].as_str()?.into();
    seat.served_family = family.into();
    seat.served_model = model.into();
    seat.verdict = verdict.into();
    let answer = row["text"].as_str().unwrap_or_default();
    for (level, _) in unquoted_lines(answer).filter_map(finding_head) {
        match level {
            "HIGH" => seat.high += 1,
            "MED" => seat.med += 1,
            "LOW" => seat.low += 1,
            _ => {}
        }
    }
    seat.guarded_paths = unquoted_lines(answer)
        .filter(|line| vote_coverage(line))
        .collect::<Vec<_>>()
        .join("\n");
    Some(witness)
}
