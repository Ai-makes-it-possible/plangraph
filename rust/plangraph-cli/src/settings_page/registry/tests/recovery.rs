use super::*;

/// A readable registry and a uniquely masked row keep the time of a silent reader.
#[test]
fn registry_recovery_keeps_one_masked_answer_when_only_inventory_is_missing() {
    let mut fixture = Fixture::new(LIST);
    fixture.home(".config/plangraph/scrub-words.txt", "re:^near$\n");
    let configured = configured(&[host("near", &[], json!({"mem_floor_mb":900}))]);
    fixture.home(".config/plangraph/hosts.json", &configured);
    let report = load("near", json!({"mem_floor_mb":800}), 30);
    fixture.agents = Some(
        json!({FIELD:history([], [report])})
            .to_string()
            .into_bytes(),
    );
    let id = "hosts.json#hosts.[redacted].caps.mem_floor_mb";
    let before = fixture.document();
    let limit = row(&before, id);
    assert_eq!(limit["in_force"], "no");
    assert_eq!(limit["value"], "900");
    assert_eq!(limit["running"], "800");
    assert_eq!(limit["seen_on"], "[redacted]");
    let answered_at = limit["answered_at"].as_str().unwrap();
    fixture.previous = Some(before.to_string().into_bytes());

    for inventory in [None, Some(b"{".to_vec())] {
        fixture.agents = inventory;
        let after = fixture.document();
        let limit = row(&after, id);
        assert_eq!(limit["in_force"], "unknown");
        assert_eq!(limit["value"], "900");
        assert_eq!(limit["answered_at"], answered_at);
        assert!(limit["running"].is_null());
        assert!(limit["seen_on"].is_null());
        assert!(!after.to_string().contains("near"));
    }
}

#[test]
fn registry_recovery_ignores_legacy_inventory_and_previously_published_disk_times() {
    let mut fixture = Fixture::new(LIST);
    let id = "hosts.json#hosts.near.caps.mem_floor_mb";
    fixture.home(
        ".config/plangraph/hosts.json",
        &configured(&[host("near", &[], json!({"mem_floor_mb":900}))]),
    );
    let observed = load("near", json!({"mem_floor_mb":800}), 20);
    let mut legacy = json!(load("near", json!({"mem_floor_mb":900}), 2));
    legacy.as_object_mut().unwrap().remove("source");
    fixture.agents = Some(
        json!({FIELD:{"near":[&observed, &legacy]}})
            .to_string()
            .into_bytes(),
    );
    let current = fixture.document();
    let limit = row(&current, id);
    assert_eq!(limit["in_force"], "no");
    assert_eq!(limit["running"], "800");
    let at = limit["answered_at"].clone();
    assert!(at.is_string());

    fixture.previous = Some(current.to_string().into_bytes());
    fixture.agents = Some(json!({FIELD:{"near":[&legacy]}}).to_string().into_bytes());
    let silent = fixture.document();
    let limit = row(&silent, id);
    assert_eq!(limit["in_force"], "unknown");
    assert_eq!(limit["answered_at"], at);
    assert!(limit["running"].is_null());

    let mut old_publication = current;
    for old in old_publication["settings"].as_array_mut().unwrap() {
        old.as_object_mut().unwrap().remove("registry_answer");
    }
    fixture.previous = Some(old_publication.to_string().into_bytes());
    let upgraded = fixture.document();
    let limit = row(&upgraded, id);
    assert_eq!(limit["in_force"], "unknown");
    assert!(limit["answered_at"].is_null());
}

#[test]
fn removed_registry_limits_leave_the_page() {
    let mut fixture = Fixture::new(LIST);
    let path = ".config/plangraph/hosts.json";
    let list = LIST.replace(
        "hosts.*.caps.max_runs",
        "hosts.near.warmup.ramp_mb.implement",
    );
    fixture.tree("configuration/settings-page.toml", &list);
    let near = host("near", &[], json!({}));
    let mut with_ramp = near.clone();
    with_ramp["warmup"]["ramp_mb"]["implement"] = 512.into();
    let far = host("far", &[], json!({}));
    fixture.home(path, &configured(&[with_ramp.clone(), far.clone()]));
    let reports = [
        test_receipt(
            "near",
            10,
            &[
                json!({"key":["hosts","near","caps","mem_floor_mb"],"value":800}),
                json!({"key":["hosts","near","warmup","ramp_mb","implement"],"value":512}),
            ],
        ),
        load("far", json!({"mem_floor_mb":800}), 10),
    ];
    fixture.agents = Some(json!({FIELD:history([], reports)}).to_string().into_bytes());
    let before = fixture.document();
    assert!(before.to_string().contains("hosts.far.caps.mem_floor_mb"));
    assert!(before
        .to_string()
        .contains("hosts.near.warmup.ramp_mb.implement"));
    fixture.previous = Some(before.to_string().into_bytes());

    let mut invalid = near.clone();
    invalid["unexpected"] = true.into();
    fixture.home(path, &configured(&[invalid]));
    let unknown = fixture.document();
    let id = "hosts.json#hosts.near.caps.mem_floor_mb";
    assert_eq!(row(&unknown, id)["in_force"], "unknown");
    assert_eq!(
        row(&unknown, id)["answered_at"],
        row(&before, id)["answered_at"]
    );
    assert!(unknown.to_string().contains("hosts.far.caps.mem_floor_mb"));
    assert!(unknown
        .to_string()
        .contains("hosts.near.warmup.ramp_mb.implement"));

    fixture.home(path, &configured(&[near]));
    let after = fixture.document().to_string();
    assert!(after.contains("hosts.near.caps.mem_floor_mb"));
    assert!(!after.contains("hosts.far.caps.mem_floor_mb"));
    assert!(!after.contains("warmup.ramp_mb.implement"));

    // File-only rows also disappear when the registry removes them.
    fixture.agents = None;
    let without_inventory = fixture.document().to_string();
    assert!(!without_inventory.contains("hosts.far.caps.mem_floor_mb"));
    assert!(!without_inventory.contains("warmup.ramp_mb.implement"));
}

#[test]
fn unreadable_sources_keep_masked_registry_rows() {
    let mut fixture = Fixture::new(LIST);
    let path = ".config/plangraph/hosts.json";
    fixture.home(".config/plangraph/scrub-words.txt", "near\nfar\n");
    fixture.home(
        path,
        r#"{"hosts":[
        {"id":"near","caps":{"mem_floor_mb":800}},
        {"id":"far","caps":{"mem_floor_mb":900}}
    ]}"#,
    );
    let previous = load("near", json!({"mem_floor_mb":800}), 30);
    fixture.agents = Some(json!({FIELD:{"near":[previous]}}).to_string().into_bytes());
    let before = fixture.document();
    fixture.previous = Some(before.to_string().into_bytes());
    fixture.home(path, "{");
    fixture.agents = Some(b"{".to_vec());
    let after = fixture.document();
    let id = "hosts.json#hosts.[redacted].caps.mem_floor_mb";
    for id in [id.to_owned(), format!("{id} (2)")] {
        let limit = row(&after, &id);
        assert_eq!(limit["registry"], true);
        assert_eq!(limit["in_force"], "unknown");
        assert_eq!(limit["reason"], "the file could not be read");
        assert!(limit["seen_on"].is_null());
    }
    assert!(row(&after, id)["answered_at"].is_string());
    assert_eq!(
        row(&after, id)["answered_at"],
        row(&before, id)["answered_at"]
    );
    assert!(row(&after, &format!("{id} (2)"))["answered_at"].is_null());
    let registry_count = |document: &Value| {
        document["settings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["registry"] == true)
            .count()
    };
    assert_eq!(registry_count(&after), 2);

    let report = load("near", json!({"mem_floor_mb":800}), 10);
    fixture.agents = Some(json!({FIELD:{"near":[report]}}).to_string().into_bytes());
    let partial = fixture.document();
    assert_eq!(registry_count(&partial), 2);
    let limit = row(&partial, id);
    assert!(limit["answered_at"].is_string());
    assert!(limit["running"].is_null());
    assert_eq!(limit["reason"], "the file could not be read");
    assert!(row(&partial, &format!("{id} (2)"))["answered_at"].is_null());
}

#[test]
fn a_catalogued_service_reader_takes_precedence_over_a_registry_receipt() {
    let list = LIST.replace(
        r#"name = "Memory on {1}" "#,
        r#"name = "Memory on {1}", running = { env = "TEST_MEMORY_LIMIT" } "#,
    );
    let mut fixture = Fixture::new(&list);
    fixture.set("TEST_MEMORY_LIMIT", "800");
    fixture.home(
        ".config/plangraph/hosts.json",
        r#"{"hosts":[{"id":"near","caps":{"mem_floor_mb":800}}]}"#,
    );
    let report = load("near", json!({"mem_floor_mb":900}), 10);
    fixture.agents = Some(json!({FIELD:{"near":[report]}}).to_string().into_bytes());
    let doc = fixture.document();
    let limit = row(&doc, "hosts.json#hosts.near.caps.mem_floor_mb");
    assert_ne!(limit["registry"], true);
    assert_eq!(limit["in_force"], "yes");
    assert_eq!(limit["running"], "800");
}

/// A missing optional value still has its catalogue reader or default.
#[test]
fn registry_recovery_missing_ramps_keep_explicit_readers_and_defaults() {
    let list = LIST.replace(
        r#"{ key = "hosts.*.caps.max_runs", subject = "Limits", name = "Runs on {1}" }"#,
        r#"{ key = "hosts.near.warmup.ramp_mb.implement", subject = "Limits", name = "Writer ramp", running = { env = "TEST_RAMP_LIMIT" } },
    { key = "hosts.near.warmup.ramp_mb.review", subject = "Limits", name = "Reviewer ramp", default = "512" }"#,
    );
    let mut fixture = Fixture::new(&list);
    fixture.set("TEST_RAMP_LIMIT", "768");
    fixture.home(
        ".config/plangraph/hosts.json",
        &configured(&[host("near", &[], json!({}))]),
    );
    let doc = fixture.document();
    let writer = row(&doc, "hosts.json#hosts.near.warmup.ramp_mb.implement");
    assert_eq!(writer["running"], "768");
    assert!(writer["value"].is_null());
    assert_eq!(
        row(&doc, "hosts.json#hosts.near.warmup.ramp_mb.review")["default"],
        "512"
    );
}

/// Valid admission bytes cannot validate a different, malformed catalogue source.
#[test]
fn registry_recovery_does_not_compare_a_different_invalid_registry() {
    let list = LIST.replace(
        r#"installed = ".config/plangraph/hosts.json""#,
        r#"installed = ".config/plangraph/alternate.json""#,
    );
    let mut fixture = Fixture::new(&list);
    let entry = host("near", &[], json!({}));
    fixture.home(
        ".config/plangraph/hosts.json",
        &configured(std::slice::from_ref(&entry)),
    );
    let mut invalid = entry;
    invalid["unexpected"] = true.into();
    let report = load("near", json!({"mem_floor_mb":800}), 10);
    fixture.agents = Some(json!({FIELD:{"near":[report]}}).to_string().into_bytes());
    for value in [800, 801] {
        invalid["caps"]["mem_floor_mb"] = value.into();
        fixture.home(
            ".config/plangraph/alternate.json",
            &configured(&[invalid.clone()]),
        );
        let doc = fixture.document();
        let limit = row(&doc, "hosts.json#hosts.near.caps.mem_floor_mb");
        assert_eq!(limit["value"], value.to_string());
        assert_eq!(limit["in_force"], "unknown");
    }
}

/// An atomic replacement leaves the validated snapshot intact for the current report.
#[test]
fn registry_recovery_reads_the_validated_bytes_after_replacement() {
    use crate::settings_page::computer::Computer;

    let fixture = Fixture::new(LIST);
    let relative = ".config/plangraph/hosts.json";
    let good = configured(&[host("near", &[], json!({}))]);
    fixture.home(relative, &good);
    let home = fixture.path("home");
    let computer = Computer::read(&[("HOME".into(), home.to_str().unwrap().into())].into());
    assert!(computer.admission.is_some());
    fixture.home(".config/plangraph/replacement.json", r#"{"hosts":[]}"#);
    let path = home.join(relative);
    std::fs::rename(home.join(".config/plangraph/replacement.json"), &path).unwrap();
    assert_eq!(computer.read_text(&path).unwrap(), good);
}

/// Receipt timestamps and explicit service timestamps have separate histories.
#[test]
fn registry_recovery_keeps_answer_history_with_its_reader() {
    let path = ".config/plangraph/hosts.json";
    let id = "hosts.json#hosts.near.caps.mem_floor_mb";
    let service_list = LIST.replace(
        r#"name = "Memory on {1}" "#,
        r#"name = "Memory on {1}", running = { feeder = "/limits/memory", host = "near" } "#,
    );
    let mut fixture = Fixture::new(LIST);
    fixture.home(path, &configured(&[host("near", &[], json!({}))]));
    let report = load("near", json!({"mem_floor_mb":800}), 10);
    fixture.agents = Some(json!({FIELD:{"near":[report]}}).to_string().into_bytes());
    let receipt = fixture.document();
    assert_eq!(row(&receipt, id)["in_force"], "yes");
    fixture.previous = Some(receipt.to_string().into_bytes());
    fixture.tree("configuration/settings-page.toml", &service_list);
    let silent = fixture.document();
    assert!(row(&silent, id)["answered_at"].is_null());

    fixture.feeder("2030-01-02T11:59:55Z", "near", json!({"memory":800}));
    let service = fixture.document();
    assert_eq!(row(&service, id)["in_force"], "yes");
    assert!(row(&service, id)["answered_at"].as_str() > row(&receipt, id)["answered_at"].as_str());
    fixture.previous = Some(service.to_string().into_bytes());
    fixture.tree("configuration/settings-page.toml", LIST);
    let recovered = fixture.document();
    assert_eq!(row(&recovered, id)["in_force"], "yes");
    assert_eq!(
        row(&recovered, id)["answered_at"],
        row(&receipt, id)["answered_at"]
    );
    fixture.agents = None;
    assert!(row(&fixture.document(), id)["answered_at"].is_null());
}

/// A current receipt remains usable if the reporting clock moved backwards.
#[test]
fn registry_recovery_uses_the_current_receipt_when_the_answer_clock_moves_back() {
    let mut fixture = Fixture::new(LIST);
    let id = "hosts.json#hosts.near.caps.mem_floor_mb";
    fixture.home(
        ".config/plangraph/hosts.json",
        &configured(&[host("near", &[], json!({}))]),
    );
    let first = load("near", json!({"mem_floor_mb":800}), 10);
    fixture.agents = Some(json!({FIELD:{"near":[first]}}).to_string().into_bytes());
    let previous = fixture.document();
    assert_eq!(row(&previous, id)["in_force"], "yes");
    fixture.previous = Some(previous.to_string().into_bytes());
    let second = load("near", json!({"mem_floor_mb":801}), 11);
    fixture.agents = Some(json!({FIELD:{"near":[second]}}).to_string().into_bytes());
    let current = fixture.document();
    assert_eq!(row(&current, id)["in_force"], "no");
    assert_eq!(row(&current, id)["running"], "801");
    assert!(row(&current, id)["answered_at"].as_str() < row(&previous, id)["answered_at"].as_str());
}
