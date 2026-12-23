//! What a failed step, a dry run and an unshowable key may say; answers may be large.
use super::*;

#[test]
fn a_refused_write_names_its_step_and_status_and_never_the_content() {
    let graph = graph(vec![], vec![]);
    graph.lock().unwrap().answers = vec![(
        "insert MemoryRecord",
        403,
        r#"{"error":"Private rule body is not allowed"}"#,
    )];
    let mut memory = session(&graph);
    let entries = import(&mut memory, &[file("a.md", "Private rule body")], false);
    assert_eq!(
        reasons(&entries),
        [Some(
            "Unverified (write-record: http-403, read-back: fact absent)"
        )]
    );
}

#[test]
fn a_failed_read_names_its_step_and_answer_class() {
    for (query, status, body, reason) in [
        (
            "memorySnapshot",
            401,
            "{}",
            "Unavailable (read-head: http-401)",
        ),
        (
            "memoryRecallStates",
            200,
            "no json",
            "Unverified (read-states: not-json)",
        ),
        (
            "memoryRecallStates",
            200,
            r#"{"graph_commit_id":"c0","row_count":1,"rows":[{}]}"#,
            "Unverified (decode: missing project)",
        ),
    ] {
        let graph = graph(vec![], vec![]);
        graph.lock().unwrap().answers = vec![(query, status, body)];
        let entries = import(&mut session(&graph), &[file("a.md", "A rule.")], false);
        assert_eq!(reasons(&entries), [Some(reason)]);
    }
}

#[test]
fn a_project_answer_of_three_mebibytes_is_read() {
    let content = "a plain word ".repeat(250_000);
    let graph = graph(
        vec![record("Rule", "large", &content, NOTES, "builder")],
        vec![state("Rule", "large", false)],
    );
    let mut memory = session(&graph);
    assert_eq!(listed(&mut memory), (vec!["large".into()], Value::Null));
}

#[test]
fn a_failed_write_keeps_its_name_beside_the_failed_read_back() {
    let graph = graph(vec![], vec![]);
    graph.lock().unwrap().answers = vec![
        ("insert MemoryRecord", 500, "{}"),
        ("memorySnapshot", 500, "{}"),
    ];
    let entries = import(&mut session(&graph), &[file("a.md", "A rule.")], false);
    assert_eq!(
        reasons(&entries),
        [Some("Outage (write-record: http-500, read-head: http-500)")]
    );
}

#[test]
fn only_a_commit_field_that_is_null_is_a_no_op() {
    for (body, class) in [
        (r#"{"commit":null}"#, "commit-null"),
        ("{}", "answer not understood"),
        (r#"{"commit":{}}"#, "no-receipt"),
    ] {
        let graph = graph(vec![], vec![]);
        graph.lock().unwrap().answers = vec![("insert MemoryRecord", 200, body)];
        let entries = import(&mut session(&graph), &[file("a.md", "A rule.")], false);
        let reason = format!("Unverified (write-record: {class}, read-back: fact absent)");
        assert_eq!(reasons(&entries), [Some(reason.as_str())]);
    }
}

#[test]
fn a_dry_run_refuses_an_update_whose_history_copy_is_closed() {
    let graph = graph(vec![], vec![]);
    let mut memory = session(&graph);
    import(&mut memory, &[file("a.md", "Old rule.")], false);
    let old = memory.recall("plangraph").unwrap().saved.remove(0);
    let copy = crate::io::revision_slug(&old);
    let row = record("Rule", &copy, "Other.", NOTES, "scanner@a");
    graph.lock().unwrap().records.push(row);
    let changed = [file("a.md", "New rule.")];
    for dry_run in [true, false] {
        let entries = import(&mut memory, &changed, dry_run);
        let reason = format!("unfinished record {copy}");
        assert_eq!(reasons(&entries), [Some(reason.as_str())]);
    }
}

#[test]
fn a_credential_stored_as_a_key_is_counted_and_never_shown() {
    // Made up here: a long mixed run that the redaction refuses.
    let made_up: String = (0..48)
        .map(|n| char::from_digit(n % 36, 36).unwrap())
        .collect();
    let records = vec![
        record("Rule", &made_up, "Good.", NOTES, "builder"),
        record(&made_up, "as-kind", "Good.", NOTES, "builder"),
    ];
    let graph = graph(records.clone(), vec![]);
    let out = recall(&mut session(&graph), "true");
    assert!(!out.contains(&made_up));
    let hidden = "one unfinished record with a key that cannot be shown";
    let out: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(out["unfinished"], json!([hidden, hidden]));
    let mut copy = json!({"version":1,"commit":"c0","pulled_at_unix":1}).to_string();
    for data in records {
        copy += &format!("\n{}", json!({"type":"MemoryRecord","data":data}));
    }
    let end = json!({"baseline":{"snapshot_commit_id":"c0","resume_cursor":"x"}});
    copy += &format!("\n{end}\n");
    let directory = tempfile::tempdir().unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(directory.path().join("graph-copy.jsonl"))
        .unwrap()
        .write_all(copy.as_bytes())
        .unwrap();
    let (offline, _) = crate::local_copy::load(directory.path(), "plangraph", 1).unwrap();
    assert_eq!(offline.unfinished.len(), 2);
    assert!(!format!("{:?}", offline.unfinished).contains(&made_up));
}
