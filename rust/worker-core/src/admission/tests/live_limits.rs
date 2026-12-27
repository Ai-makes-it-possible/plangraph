use super::*;

fn live_request() -> Request {
    let mut host = reading("worker", 32, 24, 8, 0.0);
    host["live"] = json!(true);
    host["swap_total_mb"] = json!(10240);
    host["release"] = json!({
        "launch_protocol":1, "run_record_schema":1, "placement_record_schema":1,
        "activation":"active", "installed_at":1000, "behind_main":0
    });
    serde_json::from_value(json!({
        "now":1000, "class":"writer", "demand":{"mem_mb":1024,"cores":1.0},
        "hosts":[host]
    }))
    .unwrap()
}

#[test]
fn live_limits_require_measured_installed_lag() {
    let mut request = live_request();
    request.hosts[0].release.as_mut().unwrap().behind_main = None;
    for lag in [None, Some(0), Some(12)] {
        request.hosts[0]
            .capabilities
            .as_mut()
            .unwrap()
            .checkout_behind_main = lag;
        let choice = decide(&request).unwrap();
        assert!(choice.host.is_none());
        assert_eq!(
            choice.refusals[0].reason,
            "unknown: installed release lag behind main"
        );
    }
}

#[test]
fn live_limits_use_available_memory_even_with_no_runs() {
    let mut request = live_request();
    request.hosts[0].mem_available_mb = Some(2048);
    let choice = decide(&request).unwrap();
    assert!(choice.host.is_none());
    assert!(choice.refusals[0].reason.contains("mem 2048 MiB < need"));
}

#[test]
fn live_limits_refuse_missing_available_memory() {
    let mut request = live_request();
    request.hosts[0].mem_available_mb = None;
    let choice = decide(&request).unwrap();
    assert!(choice.host.is_none());
    assert_eq!(choice.refusals[0].reason, "unknown: available memory");
}

#[test]
fn live_limits_refuse_stale_memory() {
    let mut request = live_request();
    request.now += 121;
    let choice = decide(&request).unwrap();
    assert!(choice.host.is_none());
    assert_eq!(choice.refusals[0].reason, "unknown: reading 121 s old");
}

#[test]
fn live_limits_refuse_nearly_full_swap_even_when_swap_in_is_idle() {
    let mut request = live_request();
    request.hosts[0].swap_used_mb = Some(9728);
    let choice = decide(&request).unwrap();
    assert!(choice.host.is_none());
    assert!(choice.refusals[0].reason.contains("swap nearly full"));
    request.hosts[0].swap_used_mb = Some(9000);
    assert_eq!(decide(&request).unwrap().host.as_deref(), Some("worker"));
    request.hosts[0].swap_total_mb = Some(0);
    request.hosts[0].swap_used_mb = Some(0);
    assert_eq!(decide(&request).unwrap().host.as_deref(), Some("worker"));
}
/// Only compatible, fully activated releases stay eligible while main advances.
#[test]
fn placement_uses_release_contract_instead_of_commit_equality() {
    let mut behind = reading("behind", 32, 24, 8, 0.0);
    behind["ts"] = json!(100_000);
    behind["capabilities"]["checked_at"] = json!(100_000);
    behind["release"] = json!({
        "launch_protocol":1, "run_record_schema":1, "placement_record_schema":1,
        "activation":"active", "installed_at":99_000, "behind_main":16
    });
    let mut request: Request = serde_json::from_value(json!({
        "now":100_000, "class":"writer", "demand":{"mem_mb":1024,"cores":1.0},
        "hosts":[behind]
    }))
    .unwrap();
    let choice = decide(&request).unwrap();
    assert_eq!(choice.host.as_deref(), Some("behind"));
    assert!(choice.observations["behind"].contains("behind by 16"));
    assert!(choice.inputs["behind"].contains("behind_main=16"));

    let first_refused = super::release::MAX_COMMITS_BEHIND_MAIN + 1;
    for checkout_lag in [false, true] {
        let mut old = behind.clone();
        if checkout_lag {
            old["capabilities"]["checkout_behind_main"] = json!(first_refused);
        } else {
            old["release"]["behind_main"] = json!(first_refused);
        }
        request.hosts[0] = serde_json::from_value(old).unwrap();
        let choice = decide(&request).unwrap();
        assert!(choice.host.is_none());
        assert!(choice.refusals[0]
            .reason
            .contains(&format!("behind main by {first_refused} commits")));
    }
    request.hosts[0] = serde_json::from_value(behind.clone()).unwrap();

    let mut current = behind.clone();
    current["host"] = json!("current");
    current["release"]["behind_main"] = json!(0);
    request.hosts.push(serde_json::from_value(current).unwrap());
    request.last_host = Some("behind".into());
    assert_eq!(decide(&request).unwrap().ranking, ["current", "behind"]);

    for (field, value, reason) in [
        ("launch_protocol", json!(2), "launch protocol mismatch"),
        ("run_record_schema", json!(2), "run record schema mismatch"),
        (
            "placement_record_schema",
            json!(2),
            "placement record schema mismatch",
        ),
        ("activation", json!("failed"), "failed activation"),
        ("activation", json!("partial"), "half activation"),
        ("installed_at", json!(13_599), "install older than 24 hours"),
    ] {
        let mut rejected = behind.clone();
        rejected["release"][field] = value;
        request.hosts[0] = serde_json::from_value(rejected).unwrap();
        let choice = decide(&request).unwrap();
        assert_eq!(choice.host.as_deref(), Some("current"));
        assert!(
            choice.refusals[0].reason.contains(reason),
            "{field}: {choice:?}"
        );
    }
}
