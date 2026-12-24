use super::*;
use crate::provider_state_config::Defaults;

#[test]
fn on_needs_the_route_gate_and_an_invalid_override_never_falls_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("reliability.json");
    let effective = |env, gate, role| switch(env, gate, &path, role).effective;
    assert_eq!(effective(None, None, "implement"), Mode::Off);
    std::fs::write(&path, r#"{"health":{"review":"shadow"},"route_gate":"on"}"#).unwrap();
    assert_eq!(effective(None, None, "review"), Mode::Shadow);
    assert_eq!(effective(None, None, "implement"), Mode::Off);
    assert_eq!(effective(Some("on"), None, "implement"), Mode::On);
    assert_eq!(effective(Some("bogus"), None, "review"), Mode::Off);
    let refused = switch(Some("on"), Some("shadow"), &path, "implement");
    assert_eq!(
        (refused.requested, refused.effective, refused.route_gate),
        (Mode::On, Mode::Off, Mode::Shadow)
    );
    assert_eq!(effective(Some("on"), Some("yes"), "implement"), Mode::Off);
}

#[test]
fn only_https_or_loopback_http_without_credentials_in_the_url_is_read() {
    use crate::provider_state_config::health_url;
    for (base, url) in [
        (
            "https://gateway.invalid/v1",
            "https://gateway.invalid/api/monitoring/health",
        ),
        (
            "https://gateway.invalid/omni/v1/",
            "https://gateway.invalid/omni/api/monitoring/health",
        ),
        (
            "http://127.0.0.1:4010",
            "http://127.0.0.1:4010/api/monitoring/health",
        ),
        (
            "http://localhost:1/v1",
            "http://localhost:1/api/monitoring/health",
        ),
    ] {
        assert_eq!(health_url(base).as_deref(), Some(url), "{base}");
    }
    for base in [
        "http://gateway.invalid",
        "https://user@127.0.0.1",
        "https://gateway.invalid/v1?key=1",
        "https://gateway.invalid/#x",
        "file:///etc/hosts",
        "gateway.invalid",
    ] {
        assert_eq!(health_url(base), None, "{base}");
    }
}

#[test]
fn a_binding_that_is_absent_or_malformed_reads_nothing() {
    // Absolute on every platform.
    let home = std::env::temp_dir().join("home");
    let read = |config: Value, defaults: Defaults| {
        provider_state_config::settings(&config, Some(&home), defaults)
    };
    let defaults = || Defaults {
        endpoint: Some("https://gateway.invalid".into()),
        host_key: true,
    };
    let leg = json!({"model":"m","harness":"opencode","gateway":"default",
        "breaker":null,"window_model":"m"});
    let config = |version: u64, gateways: Value| {
        json!({"health_provider":{"version":version, "gateways":gateways,
            "legs":{"a":leg.clone(), "b":{"model":"m"}}}})
    };
    let all = read(config(1, json!({"default":{}})), defaults());
    assert_eq!(all.gateways["default"].credential, None);
    // A host without a key file of its own binds no gateway that names none.
    let keyless = Defaults {
        host_key: false,
        ..defaults()
    };
    let none = read(config(1, json!({"default":{}})), keyless);
    assert!(none.gateways.is_empty() && none.legs.is_empty());
    assert_eq!(all.legs.keys().collect::<Vec<_>>(), ["a"]);
    for (version, gateways) in [
        (2, json!({"default":{}})),
        // Only the default gateway borrows the operator's endpoint and key.
        (1, json!({"other":{}})),
        (1, json!({"default":{"token":"x"}})),
        (1, json!({"default":{"credential_file":"relative"}})),
        (1, json!({"default":{"base_url":"http://gateway.invalid"}})),
    ] {
        let none = read(config(version, gateways.clone()), defaults());
        assert!(
            none.gateways.is_empty() && none.legs.is_empty(),
            "{gateways}"
        );
    }
    let other = json!({"other":{"base_url":"https://other.invalid","credential_file":"~/o"}});
    let settings = read(config(1, other), Defaults::default());
    assert_eq!(settings.gateways["other"].credential, Some(home.join("o")));
}

/// Legs as `(name, tier, family)`; the name is also the model and route key.
fn fixture_legs(legs: &[(&str, &str, &str)]) -> Vec<Leg> {
    legs.iter()
        .enumerate()
        .map(|(position, &(name, tier, family))| Leg {
            info: LegInfo {
                leg_key: position.to_string(),
                family: family.into(),
                tier: 0,
                route_key: name.into(),
                model: name.into(),
            },
            tier: tier.into(),
            id: name.into(),
            binding: None,
        })
        .collect()
}

fn outcome(model: &str, ts: i64, class: &str, reset_at: Option<i64>) -> Row {
    crate::health_report::health_row(&json!({"leg_key":model, "route_key":model,
        "role":"implement", "ts":ts, "outcome":class, "run_id":format!("run-{model}"),
        "reset_at":reset_at}))
    .unwrap()
}

#[test]
fn health_reorders_one_tier_only_and_floors_the_last_leg_of_a_family() {
    let now = 1_800_000_000;
    // `a` waits for its probe and `b` is a heuristic suspension.
    let rows = [
        outcome("a", now - 100, "QUOTA", Some(now - 1)),
        outcome("b", now - 10, "HANG_SILENT", None),
    ];
    let legs = fixture_legs(&[("a", "t1", "x"), ("b", "t2", "y"), ("c", "t1", "z")]);
    let alone = project(&legs, Role::Implement, &rows, &[None, None, None], now);
    assert_eq!(alone.kept, [2, 1, 0], "b keeps its tier's place");
    assert!(alone.dropped.is_empty() && alone.would_reorder);

    // With a healthy member of its family, `b` is not the family's last leg.
    let legs = fixture_legs(&[
        ("a", "t1", "x"),
        ("b", "t2", "y"),
        ("c", "t1", "z"),
        ("d", "t2", "y"),
    ]);
    let peer = project(
        &legs,
        Role::Implement,
        &rows,
        &[None, None, None, None],
        now,
    );
    assert_eq!(peer.kept, [2, 3, 0]);
    assert_eq!(peer.dropped, [1]);
}

#[test]
fn an_outcome_at_least_as_fresh_as_the_provider_limit_wins() {
    let now = 1_800_000_000;
    let legs = fixture_legs(&[("a", "t1", "x"), ("b", "t1", "y")]);
    let limit = ProviderState {
        until: Some(now + 3600),
        observed_s: now - 100,
    };
    let dropped = |ts| {
        let rows = [outcome("a", ts, "QUOTA", Some(now - 10))];
        let limits = [Some(limit.clone()), None];
        project(&legs, Role::Implement, &rows, &limits, now).dropped
    };
    assert_eq!(
        dropped(now - 200),
        [0],
        "an older outcome yields to the limit"
    );
    assert!(dropped(now - 100).is_empty(), "a tie goes to the outcome");
    assert!(dropped(now - 50).is_empty());
    // A limit that the next read no longer reports closes nothing.
    let cleared = project(&legs, Role::Implement, &[], &[None, None], now);
    assert!(cleared.dropped.is_empty());
}

#[test]
fn a_dropped_first_seat_leaves_no_leg_to_promote_into_it() {
    let rewritten = |reason: &str, seats: Value| {
        let mut plan = json!({"legs":[{"id":"a"},{"id":"b"},{"id":"c"}],
            "first_leg":{"id":"a"}, "review_seats":seats,
            "seat_coverage":[{"leg":"a"},{"leg":"b"}],
            "smart_review_candidates":["a","c"], "reasons":[reason, "kept"]});
        crate::overlay_rewrite::rewrite(&mut plan, &[1, 2], &["a"]);
        plan
    };
    let pair = || json!([{"id":"a"},{"id":"b"}]);
    // A smart route loses its seat even while another seat survives.
    let lost = rewritten("smart_review_muse_seat", pair());
    assert_eq!(lost["health_seat_lost"], true);
    for field in ["review_seats", "seat_coverage", "smart_review_candidates"] {
        assert_eq!(lost[field], json!([]), "{field}");
    }
    assert_eq!(lost["reasons"], json!(["kept"]));
    // A required pair keeps its surviving seat and that seat's coverage.
    let survivor = rewritten("required_review_pair", pair());
    assert_eq!(survivor["first_leg"]["id"], "b");
    assert_eq!(survivor["seat_coverage"], json!([{"leg":"b"}]));
    assert!(survivor.get("health_seat_lost").is_none());
    let none = rewritten("required_review_pair", json!([{"id":"a"}]));
    assert_eq!(none["health_seat_lost"], true);
}
