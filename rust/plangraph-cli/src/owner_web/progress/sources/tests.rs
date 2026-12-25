use super::*;
use serde_json::json;

const NOW: i64 = 1_800_000_000;

/// Make the minimum complete view of a project with ready work.
fn observations() -> (Value, Value, Value, Value) {
    let at = chrono::DateTime::from_timestamp(NOW, 0)
        .unwrap()
        .to_rfc3339();
    let plan =
        json!({"generated":at,"items":[{"project":"sample-project","key":"sample-project:A"}]});
    let groups = json!({"schema":1,"projects":[{"project":"sample-project"}]});
    let agents = json!({"generated_at":at,"hosts":[{"host":"sample-host","collected_at":at,
        "readable":true,"agents":[],"resources":{"places":{"used":0,"allowed":1}}}]});
    let ready = json!({"items":[{"project":"sample-project","key":"sample-project:A"}]});
    (plan, groups, agents, ready)
}

/// Distinguish positive evidence of the three operational holds and an owner wait.
#[test]
fn project_sources_explain_each_cause() {
    let (plan, groups, mut agents, mut ready) = observations();
    let read = |agents: &Value, ready: &Value, quota| {
        sample(
            Some(&plan),
            Some(&groups),
            Some(agents),
            Some(ready),
            Some(quota),
            NOW,
            |_| Some(None),
        )
        .readings[0]
            .cause
    };
    assert_eq!(read(&agents, &ready, false), Cause::NoSession);
    assert_eq!(read(&agents, &ready, true), Cause::ModelUsedUp);
    agents["hosts"][0]["resources"]["places"]["used"] = json!(1);
    assert_eq!(read(&agents, &ready, false), Cause::NoFreeComputer);
    ready["items"][0]["operator"] = json!(true);
    assert_eq!(read(&agents, &ready, true), Cause::WaitsForOwner);
}

/// Missing or incomplete sources carry names and don't produce a no-work reading.
#[test]
fn project_sources_name_unread_inventory_and_ready() {
    let (plan, groups, mut agents, ready) = observations();
    agents["hosts"][0]["failed_sources"] = json!([{"source":"fixture-runner"}]);
    agents["hosts"][0]["resources"] = Value::Null;
    let result = sample(
        Some(&plan),
        Some(&groups),
        Some(&agents),
        Some(&ready),
        Some(false),
        NOW,
        |_| Some(None),
    );
    assert!(result.unread.contains("Writer inventory (agents.json)"));
    assert!(result
        .unread
        .contains("Writer inventory source fixture-runner"));
    assert!(result.unread.contains("Writer places (agents.json)"));
    assert_eq!(result.readings[0].ready, None);
    let result = sample(Some(&plan), Some(&groups), None, None, None, NOW, |_| None);
    assert!(result.unread.contains("Keeper ready items"));
    assert!(result.unread.contains("Feeder model budget decision"));
    assert_eq!(result.readings[0].ready, None);
}
