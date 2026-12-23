//! Check how the fixture's two owned paths roll up into Keeper family receipts.
use pg_worker_core::review_split::REQUIRED_LEGS;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// Compare the receipt with the exact contributing runs from the witnessed parts.
pub(super) fn assert_receipt_sources(receipt: &Value, checked: &[Value]) {
    let item = receipt["key"].as_str().unwrap();
    let path = match item {
        "demo:REVIEW" => "negative/sample.rs",
        "demo:PASS" => "positive/sample.rs",
        _ => panic!("unexpected routed fixture item: {item}"),
    };
    let negative = item == "demo:REVIEW";
    let mut sources = BTreeMap::<_, Vec<_>>::new();
    let mut dissenting = BTreeSet::new();
    for run in checked {
        let paths = run["part"]["paths"].as_array().unwrap();
        assert!(paths.iter().all(|path| matches!(
            path.as_str(),
            Some("negative/sample.rs" | "positive/sample.rs")
        )));
        let served = run["witness"]["family"].as_str().unwrap();
        let family = REQUIRED_LEGS
            .iter()
            .find(|leg| leg.matches_family(served))
            .expect("required serving family")
            .family;
        let applies = paths.is_empty() || paths.iter().any(|entry| entry == path);
        match run["verdict"].as_str().unwrap() {
            "PASS" if applies => (),
            "PASS" => continue,
            "REQUEST_CHANGES" => {
                assert_eq!(family, "muse");
                assert!(paths.iter().any(|entry| entry == "negative/sample.rs"));
                // The launcher can emit dissent only about the REVIEW item's file.
                if !negative {
                    continue;
                }
                dissenting.insert(family);
            }
            verdict => panic!("unexpected routed fixture verdict: {verdict}"),
        }
        sources
            .entry(family)
            .or_default()
            .push(run["run_id"].as_str().unwrap());
    }

    assert_eq!(
        sources.keys().copied().collect::<Vec<_>>(),
        ["deepseek", "muse"]
    );
    assert_eq!(!dissenting.is_empty(), negative);
    let rows = receipt["families"].as_array().unwrap();
    assert_eq!(rows.len(), sources.len());
    for row in rows {
        let family = row["family"].as_str().unwrap();
        let mut ids = sources
            .remove(family)
            .expect("unique witnessed receipt family");
        ids.sort_unstable();
        assert_eq!(
            row["source_run_ids"],
            json!(ids),
            "{item} {family} contributing runs"
        );
        let disposition = if dissenting.contains(family) {
            "changes_requested"
        } else if negative {
            "recorded"
        } else {
            "passed"
        };
        assert_eq!(row["disposition"], disposition, "{item} {family}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Include two dissenting parts and one shared passing part from the same family.
    fn mixed_receipt() -> (Value, Vec<Value>) {
        let checked = [
            (
                "run-c",
                "muse",
                "REQUEST_CHANGES",
                vec!["negative/sample.rs"],
            ),
            (
                "run-a",
                "meta",
                "PASS",
                vec!["negative/sample.rs", "positive/sample.rs"],
            ),
            ("run-d", "deepseek", "PASS", vec!["negative/sample.rs"]),
            (
                "run-b",
                "muse",
                "REQUEST_CHANGES",
                vec!["negative/sample.rs"],
            ),
            ("run-e", "deepseek", "PASS", vec!["positive/sample.rs"]),
        ]
        .into_iter()
        .map(|(id, family, verdict, paths)| {
            json!({
                "run_id":id,"witness":{"family":family},"verdict":verdict,"part":{"paths":paths}
            })
        })
        .collect();
        let receipt = json!({"key":"demo:REVIEW","families":[
            {"family":"deepseek","source_run_ids":["run-d"],"disposition":"recorded"},
            {"family":"muse","source_run_ids":["run-a","run-b","run-c"],"disposition":"changes_requested"}
        ]});
        (receipt, checked)
    }

    /// A mixed family receipt accounts for every run regardless of arrival order.
    #[test]
    fn mixed_part_results_preserve_family_sources() {
        let (receipt, mut checked) = mixed_receipt();
        assert_receipt_sources(&receipt, &checked);
        checked.reverse();
        assert_receipt_sources(&receipt, &checked);
        let positive = json!({"key":"demo:PASS","families":[
            {"family":"deepseek","source_run_ids":["run-e"],"disposition":"passed"},
            {"family":"muse","source_run_ids":["run-a"],"disposition":"passed"}
        ]});
        assert_receipt_sources(&positive, &checked);
    }

    /// Keeping one dissenting run still fails when the receipt loses a second one.
    #[test]
    #[should_panic(expected = "contributing runs")]
    fn mixed_receipt_rejects_an_omitted_dissent() {
        let (mut receipt, checked) = mixed_receipt();
        receipt["families"][1]["source_run_ids"] = json!(["run-a", "run-b"]);
        assert_receipt_sources(&receipt, &checked);
    }

    /// Every source in a family row must have that family's serving witness.
    #[test]
    #[should_panic(expected = "contributing runs")]
    fn mixed_receipt_rejects_a_foreign_family_run() {
        let (mut receipt, checked) = mixed_receipt();
        receipt["families"][1]["source_run_ids"] = json!(["run-b", "run-c", "run-d"]);
        assert_receipt_sources(&receipt, &checked);
    }
}
