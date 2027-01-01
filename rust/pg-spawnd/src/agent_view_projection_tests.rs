use super::*;
#[test]
fn private_words_and_unavailable_lists() {
    let dir = std::env::temp_dir().join(format!(
        "pg-words-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("words.txt");
    let word = ["synth", "word"].concat();
    let regex_word = ["mock", "pattern"].concat();
    std::fs::write(
        &path,
        format!("# comment\n\n{word}\nre:{regex_word}[0-9]+\n"),
    )
    .unwrap();
    let mut view = json!({"hosts":[{"host":word.to_uppercase(),"readable":true,
        "disks":[{"name":format!("/mnt/{word}"),"backing_drive":"E:"}],"agents":[{
        "name":format!("_{word}-{}",word.to_uppercase()), "item":format!("{regex_word}42"),
        "model":format!("long{word}tail"), "state":word,"host":word}]}]});
    mask_words(&mut view, &path);
    assert_eq!(view["hosts"][0]["host"], "[redacted]");
    assert_eq!(view["hosts"][0]["disks"][0]["name"], "/mnt/[redacted]");
    assert_eq!(view["hosts"][0]["disks"][0]["backing_drive"], "E:");
    let row = &view["hosts"][0]["agents"][0];
    assert_eq!(row["name"], "_[redacted]-[redacted]");
    assert_eq!(row["item"], "[redacted]");
    assert_eq!(row["model"], format!("long{word}tail"));
    assert_eq!(row["state"], "[redacted]");
    assert_eq!(row["host"], "[redacted]");
    for contents in [None, Some("re:[")] {
        if let Some(contents) = contents {
            std::fs::write(&path, contents).unwrap();
        } else {
            std::fs::remove_file(&path).unwrap();
        }
        mask_words(&mut view, &path);
        assert_eq!(view["hosts"][0]["reason"], "scrub_words_unavailable");
        assert_eq!(view["hosts"][0]["readable"], false);
        assert_eq!(view["hosts"][0]["agents"], json!([]));
    }
    std::fs::remove_dir_all(dir).unwrap();
}
/// Resolve the run aliases and enforce the public row shape.
#[test]
fn scalars_aliases_age_and_runtime() {
    let row = project(
        &json!({"name":true,"run_id":"worker","item_key":"PROJECT:ITEM","runtime":"invalid","started":"1970-01-01T00:00:10Z","model":[],"credential":"excluded"}),
        "local",
        None,
        Some(20.0),
    );
    assert_eq!(row["name"], "worker");
    assert_eq!(row["age_s"], 10.0);
    assert!(row["runtime"].is_null());
    assert!(row["model"].is_null());
    assert!(row["role"].is_null());
    assert!(row["writer"].is_null());
    assert_eq!(row.as_object().unwrap().len(), 20);
    assert_eq!(row["item"], "PROJECT:ITEM");
    assert_eq!(row["project"], "PROJECT");
    assert!(!row.to_string().contains("excluded"));
}
#[test]
fn malformed_hosts_and_rows_isolated() {
    let view = project_view(
        &json!({"hosts":[null,{"host":"local","readable":true,"agents":[null,{"name":"live","host":"spoofed"}]}]}),
    );
    assert_eq!(view["hosts"][0]["readable"], false);
    assert!(view["hosts"][1]["agents"][0]["name"].is_null());
    assert_eq!(view["hosts"][1]["agents"][1]["host"], "local");
}
#[test]
fn future_age_is_unknown() {
    assert!(project(&json!({"started":30}), "local", None, Some(20.0))["age_s"].is_null());
}
#[test]
fn secret_shaped_strings_are_redacted_with_an_empty_word_list() {
    let path = std::env::temp_dir().join(format!("pg-secret-words-{}", std::process::id()));
    std::fs::write(&path, "# no private words\n").unwrap();
    let secret = ["synthetic", "Credential", "0123456789"].concat();
    let mut view = json!({"hosts":[{"host":format!("Bearer {secret}"),"readable":true,"agents":[{
        "name":format!("Authorization: Bearer {secret}"),"model":"model"}]}]});
    mask_words(&mut view, &path);
    std::fs::remove_file(&path).unwrap();
    assert!(!view.to_string().contains(&secret), "{view}");
    assert_eq!(view["hosts"][0]["agents"][0]["model"], "model");
}
#[test]
fn secret_redaction_sees_the_text_before_private_words_remove_context() {
    let path = std::env::temp_dir().join(format!("pg-secret-first-{}", std::process::id()));
    std::fs::write(&path, "Bearer\n").unwrap();
    let secret = ["synthetic", "Credential", "0123456789"].concat();
    let mut view = json!({"hosts":[{"host":"local","readable":true,"agents":[{
        "name":format!("Authorization: Bearer {secret}")}]}]});
    mask_words(&mut view, &path);
    std::fs::remove_file(&path).unwrap();
    assert!(!view.to_string().contains(&secret), "{view}");
}
#[test]
fn unavailable_reasons_and_timestamps_are_allowlisted() {
    let view = project_view(&json!({"generated_at":"private-label","hosts":[
        {"host":"a","readable":false,"reason":"not_collected"},
        {"host":"b","readable":false,"reason":"scrub_words_unavailable"},
        {"host":"c","readable":false,"reason":"private-label"}]}));
    assert!(view["generated_at"].is_null());
    let reasons: Vec<_> = view["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["reason"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        reasons,
        ["not_collected", "scrub_words_unavailable", "unreadable"]
    );
    let kept = project_view(&json!({"generated_at":"2026-11-21T06:30:00Z","hosts":[]}));
    assert_eq!(kept["generated_at"], "2026-11-21T06:30:00Z");
}
#[test]
fn the_drive_that_limits_a_disk_is_published_as_a_drive_and_nothing_else() {
    let shown = |drive: Value| {
        let host = json!({"host":"local","readable":true,"agents":[],"limited_by_drive":drive});
        project_view(&json!({"hosts":[host]}))["hosts"][0].clone()
    };
    assert_eq!(shown(json!("D:"))["limited_by_drive"], "D:");
    for other in ["", "d:", "D", "DD:", "D:\\data", "/srv"] {
        assert!(
            shown(json!(other)).get("limited_by_drive").is_none(),
            "{other}"
        );
    }
    assert!(shown(json!(4)).get("limited_by_drive").is_none());
}
#[test]
fn a_private_phrase_spanning_a_secret_is_withheld_whole() {
    let path = std::env::temp_dir().join(format!("pg-span-words-{}", std::process::id()));
    std::fs::write(&path, "re:private-prefix Bearer [A-Za-z0-9]+\n").unwrap();
    let secret = ["synthetic", "Credential", "0123456789"].concat();
    let mut view = json!({"hosts":[{"host":"local","readable":true,"agents":[{
        "name":format!("x private-prefix Bearer {secret} y"),"model":"fine"}]}]});
    mask_words(&mut view, &path);
    std::fs::remove_file(&path).unwrap();
    let text = view.to_string();
    assert!(
        !text.contains(&secret) && !text.contains("private-prefix"),
        "{text}"
    );
    assert_eq!(view["hosts"][0]["agents"][0]["name"], "[redacted]");
    assert_eq!(view["hosts"][0]["agents"][0]["model"], "fine");
}
/// A source and its reason count as a pair: only what the collector writes is published.
#[test]
fn a_failed_source_is_published_only_as_a_pair_the_collector_writes() {
    let pair = |source: &str, reason: &str| json!({"source":source,"reason":reason});
    let written = [
        pair("runs", "denied"),
        pair("claude-roster", "invalid"),
        pair("host-config", "missing"),
        pair("disk", "timeout"),
        pair("places", "unreadable"),
    ];
    let never = [
        pair("runs", "timeout"),
        pair("disk", "denied"),
        pair("cores", "missing"),
        pair("claude-roster", "missing"),
        pair("private", "denied"),
    ];
    let all: Vec<_> = written.iter().chain(&never).cloned().collect();
    assert_eq!(
        failed_sources(&json!({"failed_sources":all})),
        json!(written)
    );
}
/// The schema names every field that a published computer may carry.
#[test]
fn a_computer_with_a_limiting_drive_has_only_fields_of_the_schema() {
    let host = json!({"host":"local","readable":true,"agents":[],"limited_by_drive":"D:"});
    let view = project_view(&json!({"hosts":[host]}));
    let schema = schema();
    for field in view["hosts"][0].as_object().unwrap().keys() {
        assert!(listed(&schema, "host_fields", field), "{field}");
    }
}

/// Old rows keep their shape, and new metadata passes only as typed scalars.
#[test]
fn disk_projection_keeps_floor_and_safe_backing_metadata() {
    let result = super::disks(&serde_json::json!([
        {"name":"old", "free_gb":8},
        {"name":"guest","limit_gb":3,"backing_drive":"E:","usable_free_gb":4,"backing_unknown":false,"profiled":true},
        {"name":"invalid","limit_gb":-1,"backing_drive":"fixture.vhdx","usable_free_gb":"private"}
    ]));
    assert_eq!(result[0].get("limit_gb"), Some(&serde_json::Value::Null));
    assert_eq!(result[0]["profiled"], false);
    assert_eq!(result[1]["profiled"], true);
    assert_eq!(result[1]["limit_gb"], 3.0);
    assert_eq!(result[1]["backing_drive"], "E:");
    assert_eq!(result[1]["usable_free_gb"], 4.0);
    assert_eq!(result[2]["limit_gb"], serde_json::Value::Null);
    assert_eq!(result[2]["backing_drive"], serde_json::Value::Null);
    assert_eq!(result[2]["usable_free_gb"], serde_json::Value::Null);
}
