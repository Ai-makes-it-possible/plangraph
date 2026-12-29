use super::*;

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
        Receipt::registry(&with_ramp, now().timestamp() - 10).unwrap(),
        Receipt::registry(&far, now().timestamp() - 10).unwrap(),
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
