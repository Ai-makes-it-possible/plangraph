//! Load the exact checked witness for a GO seat.
use super::{required_review_leg, Part, Seat};

pub(super) fn read_review(path: &str) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{path}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{path}: not a file"));
    }
    std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))
}

/// A run reference must be verified by the private broker before its answer can count.
pub(super) fn read_go_evidence(
    seat: &Seat,
    part: &Part,
    project: &str,
    family: &dyn Fn(&str) -> String,
) -> Result<(String, bool), String> {
    let Some(reference) = seat.review_file.strip_prefix("run:") else {
        return read_review(&seat.review_file).map(|answer| (answer, false));
    };
    let (run, scope) = reference
        .split_once('@')
        .ok_or("checked review reference needs a run ID and a canonical item in this project")?;
    let (item, part_scope) = scope
        .split_once('/')
        .map_or((scope, None), |(item, binding)| (item, Some(binding)));
    if !item
        .split_once(':')
        .is_some_and(|(owner, _)| owner == project)
    {
        return Err("checked review item is outside the GO project".into());
    }
    let result = pg_worker_core::review_split::checked_review(run, item, &part.head)?;
    validate_checked_seat(seat, part, part_scope, &result, family)
}

/// Enforce the part and serving witness returned by the common checked-result reader.
fn validate_checked_seat(
    seat: &Seat,
    part: &Part,
    part_scope: Option<&str>,
    result: &serde_json::Value,
    family: &dyn Fn(&str) -> String,
) -> Result<(String, bool), String> {
    let part_matches = match part_scope {
        None => result["part"].is_null(),
        Some(binding) => binding.split_once('/').is_some_and(|(digest, index)| {
            result["part"]["manifest_digest"] == digest
                && index
                    .parse::<u64>()
                    .ok()
                    .is_some_and(|index| result["part"]["index"] == index)
        }),
    };
    let served = result["witness"]["family"]
        .as_str()
        .ok_or("serving family missing")?;
    let expected = family(&seat.reviewer_family);
    let known_alias = required_review_leg(&seat.leg).is_some_and(|leg| leg.matches_family(served));
    let actual = if !known_alias && family(served) != expected {
        let root = std::env::current_dir().ok();
        let table =
            pg_worker_core::writer_families::keeper_families(&[served.to_owned()], &|| {
                pg_worker_core::writer_families::python_command(root.as_deref())
            })?;
        table.get(served).cloned()
    } else {
        Some(expected.clone())
    };
    if actual.as_deref() != Some(expected.as_str())
        || result["verdict"] != "PASS"
        || result["head"] != part.head
        || !part_matches
    {
        return Err("checked review does not match the GO seat".into());
    }
    result["answer"]
        .as_str()
        .map(|answer| (answer.to_owned(), true))
        .ok_or_else(|| "checked review answer missing".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A checked GO reader still refuses foreign family, head, verdict or part.
    #[test]
    fn router_batch_rejects_checked_seat_scope_mismatches() {
        let head = "a".repeat(40);
        let manifest = "c".repeat(64);
        let part = Part {
            name: "review".into(),
            head: head.clone(),
            ci: "green".into(),
            writer_family: "openai".into(),
            writer_families: vec![],
            required_review_pair: false,
            seats: vec![],
        };
        let seat = Seat {
            leg: "opencode-go-muse-ember".into(),
            review_file: "fixture".into(),
            reviewer_family: "muse".into(),
        };
        let scope = format!("{manifest}/1");
        let correct = serde_json::json!({"head":head,"verdict":"PASS","part":{"manifest_digest":manifest,"index":1},
            "witness":{"family":"meta"},"answer":"verified"});
        let canonical = |name: &str| name.to_owned();
        assert!(validate_checked_seat(&seat, &part, Some(&scope), &correct, &canonical).is_ok());
        for (field, value) in [
            ("head", serde_json::json!("b".repeat(40))),
            ("verdict", serde_json::json!("FAIL")),
            (
                "part",
                serde_json::json!({"manifest_digest":manifest,"index":2}),
            ),
        ] {
            let mut reply = correct.clone();
            reply[field] = value;
            assert!(validate_checked_seat(&seat, &part, Some(&scope), &reply, &canonical).is_err());
        }
        let mut foreign = correct;
        foreign["witness"]["family"] = serde_json::json!("deepseek");
        assert!(validate_checked_seat(&seat, &part, Some(&scope), &foreign, &canonical).is_err());
    }
}
