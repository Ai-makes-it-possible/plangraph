//! Resume across Keeper lease changes and interrupted returns.

use super::*;

#[test]
fn native_resume_retries_a_lost_bound_claim_reply() {
    for (loss, claim_count) in [("before", 2), ("after", 1)] {
        let fixture = Fixture::new();
        let prior = fixture.record();
        let mut show = saved_claim(&fixture);
        show["claim_run_id"] = json!(RUN);
        show["lease_until"] = json!("2000-01-01T00:00:00Z");
        let request = fixture.request();
        let attempt = || {
            let mut command = keeper_command(&fixture, "demo:FIXTURE", "", Some(&show));
            command.env("FIXTURE_LOSE_BOUND_REPLY", loss);
            resume_command(&fixture, &request, command)
        };
        let refused = attempt();
        assert_eq!(refused["ok"], false, "{loss}: {refused:#}");
        assert!(
            refused["error"]
                .as_str()
                .unwrap()
                .contains("keeper unreachable"),
            "{refused:#}"
        );
        assert_eq!(fixture.record(), prior);
        assert!(fixture
            .directory
            .join("lane-claim-transition.json")
            .is_file());
        let ack = attempt();
        assert_eq!(ack["ok"], true, "{loss}: {ack:#}");
        assert_resumed(&fixture, &prior);
        wait_for_receipt_removal(&fixture);
        let calls = calls(&fixture);
        let binding = format!(r#""run_id":"{RUN}""#);
        let claims: Vec<_> = calls
            .lines()
            .filter(|line| line.contains("/v1/claim"))
            .collect();
        let releases: Vec<_> = calls
            .lines()
            .filter(|line| line.contains("/v1/release"))
            .collect();
        assert_eq!(claims.len(), claim_count, "{calls}");
        assert_eq!(releases.len(), 2, "{calls}");
        assert!(
            claims
                .iter()
                .chain(&releases)
                .all(|line| line.contains(&binding)),
            "{calls}"
        );
        assert!(
            releases[0].contains(r#""epoch":9"#) && releases[1].contains(r#""epoch":10"#),
            "{calls}"
        );
    }
}

#[test]
fn a_resume_returns_and_reacquires_its_lapsed_bound_claim() {
    let fixture = Fixture::new();
    let prior = fixture.record();
    let mut show = saved_claim(&fixture);
    show["claim_run_id"] = json!(RUN);
    show["lease_until"] = json!("2000-01-01T00:00:00Z");
    let ack = resume_with_show(
        &fixture,
        &fixture.request(),
        "demo:FIXTURE",
        "",
        Some(&show),
    );
    assert_eq!(ack["ok"], true, "{ack:#}");
    assert_resumed(&fixture, &prior);
    wait_for_receipt_removal(&fixture);
    let requests = calls(&fixture);
    let requests: Vec<_> = requests.lines().collect();
    assert_eq!(requests.len(), 4, "{requests:?}");
    assert!(requests[0].ends_with("/v1/show"), "{requests:?}");
    for (request, route) in requests[1..].iter().zip(["release", "claim", "release"]) {
        assert!(
            request.ends_with(&format!("/v1/{route}?fmt=json")),
            "{request}"
        );
        assert!(
            request.contains(&format!(r#""run_id":"{RUN}""#)),
            "{request}"
        );
    }
    assert!(requests[1].contains(r#""epoch":9"#), "{requests:?}");
    assert!(requests[3].contains(r#""epoch":10"#), "{requests:?}");
}

#[test]
fn a_later_saved_claim_is_checked_again_after_an_earlier_acquisition() {
    let fixture = Fixture::new();
    let mut prior = fixture.record();
    prior["item_keys"] = json!(["demo:FIXTURE", "demo:LATER"]);
    fs::write(fixture.directory.join("record.json"), prior.to_string()).unwrap();
    let receipt = fixture.directory.join("lane-claim.json");
    let saved = r#"{"demo:LATER":7}"#;
    fs::write(&receipt, saved).unwrap();
    let mut command = keeper_command(&fixture, "demo:LATER", "fixture-spawner", None);
    command
        .env("FIXTURE_SHOW_LATER", json!({"key":"demo:LATER","state":"claimed","epoch":7,
            "claimed_by":"fixture-spawner","claim_run_id":RUN,"lease_until":"2099-01-01T00:00:00Z"}).to_string())
        .env("FIXTURE_LATER_REPLACEMENT", json!({"key":"demo:LATER","state":"claimed","epoch":8,
            "claimed_by":"fixture-spawner","claim_run_id":"run-other","lease_until":"2099-01-01T00:00:00Z"}).to_string());
    let refused = resume_command(&fixture, &fixture.request(), command);
    assert_eq!(refused["ok"], false, "{refused:#}");
    assert!(
        refused["error"].as_str().unwrap().contains("demo:LATER"),
        "{refused:#}"
    );
    assert_eq!(fixture.record(), prior);
    assert_eq!(fs::read_to_string(&receipt).unwrap(), saved);
    let requests = calls(&fixture);
    let claim = requests
        .lines()
        .position(|line| line.contains("/v1/claim") && line.contains("demo:FIXTURE"))
        .unwrap();
    let recheck = requests
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            (line.ends_with("/v1/show") && line.contains("demo:LATER")).then_some(index)
        })
        .last()
        .unwrap();
    assert!(claim < recheck, "{requests}");
    assert!(requests
        .lines()
        .any(|line| line.contains("/v1/release") && line.contains("demo:FIXTURE")));
    assert!(!requests
        .lines()
        .any(|line| line.contains("/v1/release") && line.contains("demo:LATER")));
}
