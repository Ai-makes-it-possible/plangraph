//! What a program never takes, and why a started item goes before a new one.

use super::{class, decode_task, signal, Task};
use pg_worker_core::cleanup_policy::DEFAULT_PROJECTS;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// A started item has work on record in the Keeper's current facts: it is in review, holds
/// verified evidence of its current claim, has landed commits, an open pull request or a branch
/// named for it. A claim alone is no work. Note text, the labels `decode_task` reads from it
/// included, proves nothing.
pub(in crate::feeder) fn started(item: &Task) -> bool {
    let rows = |value: Option<&Value>| {
        value
            .and_then(Value::as_array)
            .is_some_and(|rows| !rows.is_empty())
    };
    let context = item.fields.get("context");
    let work = |name: &str| rows(context.map(|context| &context["work_exists"][name]));
    item.state.as_deref() == Some("in_review")
        || item.fields.get("merged_on_default") == Some(&Value::Bool(true))
        || proven(item)
        || rows(item.fields.get("prs"))
        || ["commits", "prs"].into_iter().any(work)
        || named_lane(item)
}

/// Whether an evidence row of the current claim passed its check. A failed row and a row of an
/// earlier claim, or one that does not say its claim, prove nothing.
fn proven(item: &Task) -> bool {
    let current = item.fields.get("epoch").and_then(Value::as_u64);
    item.fields
        .get("evidence")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|row| current.is_some() && row["epoch"].as_u64() == current && row["verified"] == true)
}

/// Whether an open branch is `lane/<id>` or `lane/feeder-<id>` of exactly this item, locally or
/// on `origin`. The Keeper lists every branch that only contains its key.
fn named_lane(item: &Task) -> bool {
    let bare = item.key.rsplit(':').next().unwrap_or_default();
    let bare = bare.to_ascii_lowercase();
    item.fields
        .get("context")
        .and_then(|context| context["work_exists"]["lanes"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .any(|branch| {
            let name = branch.to_ascii_lowercase();
            let lane = name.strip_prefix("origin/").unwrap_or(&name);
            lane.strip_prefix("lane/")
                .is_some_and(|id| id == bare || id.strip_prefix("feeder-") == Some(bare.as_str()))
        })
}

/// Speed work goes before other work of the same priority.
pub(super) fn speed(item: &Task) -> bool {
    item.fields.get("category").and_then(Value::as_str) == Some("speed")
}

/// Within the places each project holds in `items`, its started items take the earlier ones.
pub(super) fn started_first(items: &mut Vec<Task>) {
    let project = |item: &Task| {
        item.key
            .split_once(':')
            .map_or("", |(project, _)| project)
            .to_owned()
    };
    let order: Vec<String> = items.iter().map(project).collect();
    let mut queues: BTreeMap<String, Vec<Task>> = BTreeMap::new();
    for item in items.drain(..) {
        queues.entry(project(&item)).or_default().push(item);
    }
    for queue in queues.values_mut() {
        // The order also follows the pull request labels of a note, which admit nothing.
        queue.sort_by_key(|item| !(started(item) || class(item) == 0));
        queue.reverse();
    }
    items.extend(
        order
            .iter()
            .filter_map(|project| queues.get_mut(project)?.pop()),
    );
}

/// Why no program may take this item: an excluded project, or work that is a person's.
pub(super) fn never_taken(item: &Task) -> Option<&'static str> {
    let text = |name: &str| item.fields.get(name).and_then(Value::as_str).unwrap_or("");
    let project = item.key.split_once(':').map_or("", |(project, _)| project);
    let owner = text("owner")
        .to_ascii_lowercase()
        .trim_end_matches(|c: char| c.is_ascii_digit() || c == '-')
        .to_owned();
    if DEFAULT_PROJECTS
        .iter()
        .any(|excluded| project == *excluded || owner.ends_with(excluded))
    {
        Some("excluded_project")
    } else if matches!(owner.as_str(), "owner" | "operator")
        || item.fields.get("operator").is_some_and(signal)
        || matches!(text("kind"), "question" | "decision" | "operator_task")
    {
        Some("owner_item")
    } else {
        None
    }
}

/// Keep the ready items that `reason` accepts and return a skip row for every other one.
fn drop_items(ready: &mut Value, reason: impl Fn(&Task) -> Option<String>) -> Vec<Value> {
    let mut skipped = Vec::new();
    if let Some(items) = ready["items"].as_array_mut() {
        items.retain(|row| {
            let why = decode_task(row).ok().and_then(|item| reason(&item));
            if let Some(why) = &why {
                skipped.push(json!({"item_key":row["key"],"reason":why}));
            }
            why.is_none()
        });
    }
    skipped
}

/// Remove the items no program may take, saying why for each.
pub(in crate::feeder) fn drop_never_taken(ready: &mut Value) -> Vec<Value> {
    drop_items(ready, |item| never_taken(item).map(str::to_owned))
}

/// Above the bound of open pull requests, or when they cannot be counted, only started items
/// stay. Returns the skip rows and what the tick reports.
pub(in crate::feeder) fn bound_open_pulls(
    ready: &mut Value,
    bound: usize,
    open: Result<usize, String>,
) -> (Vec<Value>, Value) {
    let reason = match &open {
        Ok(open) if *open <= bound => None,
        Ok(open) => Some(format!("{open} pull requests open, bound {bound}")),
        Err(error) => Some(format!("open pull requests unknown: {error}")),
    };
    let before = ready["items"].as_array().map_or(0, Vec::len);
    let only_started = reason.is_some();
    let open = open.ok();
    let skipped = reason.map_or_else(Vec::new, |reason| {
        drop_items(ready, |item| {
            (!started(item)).then(|| format!("only_started_items: {reason}"))
        })
    });
    let report = json!({
        "bound":bound,"open":open,"only_started_items":only_started,
        "ready_items":before,"held_back":skipped.len(),
    });
    (skipped, report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(row: Value) -> Task {
        decode_task(&row).unwrap()
    }

    /// Above the bound the report counts the ready items and those held back, so a dry run that
    /// proposes nothing still shows what it picked from.
    #[test]
    fn the_open_pull_report_counts_ready_and_held_back_items() {
        let mut ready = json!({"items":[
            {"key":"one:NEW-1"},
            {"key":"one:NEW-2"},
            {"key":"one:PR-1","context":{"work_exists":{"prs":[1]}}},
        ]});
        let (skipped, report) = bound_open_pulls(&mut ready, 20, Ok(33));
        assert_eq!(skipped.len(), 2);
        assert_eq!(
            (&report["ready_items"], &report["held_back"]),
            (&json!(3), &json!(2))
        );
        let mut ready = json!({"items":[{"key":"one:NEW-1"}]});
        let (skipped, report) = bound_open_pulls(&mut ready, 20, Ok(20));
        assert!(skipped.is_empty());
        assert_eq!(
            (&report["ready_items"], &report["held_back"]),
            (&json!(1), &json!(0))
        );
    }

    /// Projects keep their places; inside one project the started item comes first.
    #[test]
    fn started_items_lead_only_within_their_project() {
        let mut items: Vec<Task> = [
            json!({"key":"one:NEW-1"}),
            json!({"key":"two:NEW-1"}),
            json!({"key":"one:LANDED-1","context":{"work_exists":{"prs":[1]}}}),
            json!({"key":"one:BRANCH-1","context":{"work_exists":{"lanes":["lane/branch-1"]}}}),
            json!({"key":"two:PR-1","pr":7}),
        ]
        .into_iter()
        .map(item)
        .collect();
        started_first(&mut items);
        let keys: Vec<&str> = items.iter().map(|item| item.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "one:LANDED-1",
                "two:PR-1",
                "one:BRANCH-1",
                "one:NEW-1",
                "two:NEW-1"
            ]
        );
    }

    #[test]
    fn work_of_a_person_and_excluded_projects_are_never_taken() {
        for (row, reason) in [
            (json!({"key":"basic-analysis:A"}), "excluded_project"),
            (
                json!({"key":"plangraph:A","owner":"attended-basic-analysis-12"}),
                "excluded_project",
            ),
            (json!({"key":"plangraph:A","owner":"owner"}), "owner_item"),
            (
                json!({"key":"plangraph:A","owner":"Operator"}),
                "owner_item",
            ),
            (json!({"key":"plangraph:A","operator":true}), "owner_item"),
            (json!({"key":"plangraph:A","operator":1}), "owner_item"),
            (json!({"key":"plangraph:A","kind":"question"}), "owner_item"),
            (json!({"key":"plangraph:A","kind":"decision"}), "owner_item"),
        ] {
            assert_eq!(never_taken(&item(row.clone())), Some(reason), "{row}");
        }
        for row in [
            json!({"key":"plangraph:A"}),
            json!({"key":"plangraph:A","owner":"batch-writer-3","operator":false,"kind":"lane"}),
        ] {
            assert_eq!(never_taken(&item(row.clone())), None, "{row}");
        }
    }
}

/// A branch of `X-10` is listed on `X-1` too and does not start it.
#[cfg(test)]
#[test]
fn only_a_branch_named_for_the_item_starts_it() {
    let item = |branch: &str| {
        let work = json!({"work_exists":{"lanes":[branch]}});
        decode_task(&json!({"key":"one:AAA-1","context":work})).unwrap()
    };
    for branch in [
        "lane/aaa-10",
        "lane/feeder-aaa-10",
        "codex/batch-aaa-1-more",
        "feature/AAA-1",
        "feature/lane/aaa-1",
        "aaa-1",
    ] {
        assert!(!started(&item(branch)), "{branch}");
    }
    for branch in ["lane/AAA-1", "origin/lane/feeder-aaa-1"] {
        assert!(started(&item(branch)), "{branch}");
    }
}

/// Speed work outranks other work of equal priority, never work of a higher priority.
#[cfg(test)]
#[test]
fn speed_work_goes_before_other_work_of_the_same_priority() {
    let ready = json!({"items":[
        {"key":"one:OLD-1","priority":5,"created_at":"2027-01-01T00:00:00Z"},
        {"key":"one:FAST-1","priority":5,"category":"speed","created_at":"2027-01-02T00:00:00Z"},
        {"key":"one:HIGH-1","priority":6},
    ]});
    let keys: Vec<String> = super::eligible(&ready, &[])
        .unwrap()
        .into_iter()
        .map(|item| item.key)
        .collect();
    assert_eq!(keys, ["one:HIGH-1", "one:FAST-1", "one:OLD-1"]);
}

/// A note that quotes a label is text, not landed work.
#[cfg(test)]
#[test]
fn a_phrase_in_a_note_does_not_start_an_item() {
    for note in ["Merged part: one PR #1 at abc", "Missing (the second half)"] {
        let item = decode_task(&json!({"key":"one:AAA-1","note":note})).unwrap();
        assert!(!started(&item), "{note}");
    }
    // Labels that are read from a note order the work and prove none.
    for note in [
        "pr: 7",
        "pr_url: https://fixture.invalid/pull/7",
        "open_pr: 7",
    ] {
        let item = decode_task(&json!({"key":"one:AAA-1","note":note})).unwrap();
        assert!(!started(&item), "{note}");
    }
    let claimed = json!({"key":"one:AAA-1","state":"claimed","evidence":[],
        "context":{"work_exists":{"commits":[],"lanes":[]}}});
    assert!(!started(&decode_task(&claimed).unwrap()));
    for fact in [
        json!({"state":"in_review"}),
        json!({"merged_on_default":true}),
        json!({"epoch":3,"evidence":[{"kind":"commit","epoch":3,"verified":true}]}),
        json!({"prs":[1]}),
        json!({"context":{"work_exists":{"prs":[1]}}}),
        json!({"context":{"work_exists":{"commits":["abc"]}}}),
    ] {
        let mut item = fact.clone();
        item["key"] = json!("one:AAA-1");
        assert!(started(&decode_task(&item).unwrap()), "{fact}");
    }
    // A failed check, an earlier claim or a row that does not say either is no work.
    for row in [
        json!({"kind":"commit","epoch":3,"verified":false}),
        json!({"kind":"commit","epoch":2,"verified":true}),
        json!({"kind":"commit","verified":true}),
        json!({"kind":"commit","epoch":3}),
    ] {
        let item = json!({"key":"one:AAA-1","epoch":3,"evidence":[row]});
        assert!(!started(&decode_task(&item).unwrap()), "{row}");
    }
}
