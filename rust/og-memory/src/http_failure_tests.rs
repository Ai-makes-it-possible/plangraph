//! A failed step names itself and the class of the answer; answers may be large.
use super::*;

#[test]
fn a_refused_write_names_its_step_and_status_and_never_the_content() {
    let graph = graph(vec![], vec![]);
    graph.lock().unwrap().answer = Some((
        "insert MemoryRecord",
        403,
        r#"{"error":"Private rule body is not allowed"}"#,
    ));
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
        graph.lock().unwrap().answer = Some((query, status, body));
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
