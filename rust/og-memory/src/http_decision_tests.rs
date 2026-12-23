//! A write is decided on one reading: another writer between that reading and
//! the write restarts the decision, on every write path.
use super::*;

#[path = "http_resume_tests.rs"]
mod resume;

/// `actor` publishes `file`; without `finished` its state write is missing.
fn publishes(actor: &'static str, file: (String, Vec<u8>), finished: bool) -> Change {
    Box::new(move |graph| {
        let plan = Plan {
            project: "plangraph",
            actor,
            source_prefix: "-srv-code-plangraph",
        };
        let caps = crate::http::capabilities();
        let Some(crate::import::Candidate::Ready { envelope: e, .. }) =
            prepare(&caps, &plan, &[file]).pop()
        else {
            panic!("the file is a candidate");
        };
        let row = json!({"project":e.project,"kind":e.kind,"slug":e.slug,"content":e.content,
            "version":e.version,"sourceType":e.source.r#type,"sourcePath":e.source.path,
            "sourceHash":e.source.hash,"actor":e.actor,"relationsJson":"[]"});
        graph.put(true, row);
        if finished {
            let commit = json!({"graph_commit_id":graph.head(),"created_at":1,
                "graph_manifest_version":1});
            let receipt = crate::http::recall::bind_to(&commit.to_string(), &e);
            graph.put(
                false,
                json!({"project":e.project,"kind":e.kind,"slug":e.slug,
                "receiptJson":receipt,"superseded":false}),
            );
        }
    })
}

/// The other writer changes the kind: the feedback record becomes history.
fn reclassifies(file: (String, Vec<u8>)) -> Change {
    Box::new(move |graph| {
        let original = |s: &&Value| s["kind"] == "Rule" && s["slug"] == "a";
        let mut state = graph.states.iter().find(original).unwrap().clone();
        state["superseded"] = json!(true);
        graph.put(false, state);
        publishes("scanner@a", file, true)(graph);
    })
}

/// Every body recall shows as current and as history, sorted.
fn bodies(memory: &mut Memory<Http>) -> (Vec<String>, Vec<String>) {
    let recall = memory.recall("plangraph").unwrap();
    let sorted = |facts: Vec<crate::Envelope>| {
        let mut all: Vec<_> = facts.into_iter().map(|f| f.content).collect();
        all.sort();
        all
    };
    (sorted(recall.saved), sorted(recall.superseded))
}

/// The bodies of these files, sorted like `bodies`.
fn texts(files: &[(&str, &str)]) -> Vec<String> {
    let mut all: Vec<_> = files
        .iter()
        .map(|(claude_type, body)| String::from_utf8(typed(claude_type, "a.md", body).1).unwrap())
        .collect();
    all.sort();
    all
}

/// One import of `a.md`, written or as a dry run.
fn attempt(memory: &mut Memory<Http>, body: &str, dry_run: bool) -> Entry {
    let caps = crate::http::capabilities();
    let plan = Plan {
        project: "plangraph",
        actor: "scanner@a",
        source_prefix: "-srv-code-plangraph",
    };
    let candidates = prepare(&caps, &plan, &[file("a.md", body)]);
    apply(memory, &caps, &plan, candidates, dry_run).remove(0)
}

#[test]
fn remember_keeps_what_another_writer_saved_after_its_reading() {
    let graph = Arc::new(Mutex::new(Graph::default()));
    let theirs = publishes("scanner@a", file("a.md", "Their rule."), true);
    graph.lock().unwrap().other = Some(("insert MemoryRecord", 0, theirs));
    let mut memory = session(&graph);
    let entries = import(&mut memory, &[file("a.md", "My rule.")]);
    assert_eq!(reasons(&entries), [None]);
    assert!(entries[0].supersedes);
    let (saved, history) = bodies(&mut memory);
    assert_eq!(saved, texts(&[("feedback", "My rule.")]));
    assert_eq!(history, texts(&[("feedback", "Their rule.")]));
}

#[test]
fn an_import_checks_the_owner_on_the_reading_it_writes_from() {
    // Their record arrives before the write's reading, or after it.
    for (query, count) in [("memorySnapshot", 1), ("insert MemoryRecord", 0)] {
        for (finished, reason) in [
            (false, "AwaitingUnfinishedRecord"),
            (true, "ConflictingSource"),
        ] {
            let graph = Arc::new(Mutex::new(Graph::default()));
            let theirs = publishes("scanner@b", file("a.md", "Their rule."), finished);
            graph.lock().unwrap().other = Some((query, count, theirs));
            let entries = import(&mut session(&graph), &[file("a.md", "My rule.")]);
            assert_eq!(reasons(&entries), [Some(reason)], "{query}");
            let graph = graph.lock().unwrap();
            assert_eq!(graph.records.len(), 1);
            assert_eq!(graph.records[0]["actor"], "scanner@b");
        }
    }
}

#[test]
fn finishing_a_record_before_its_flag_keeps_what_arrived_meanwhile() {
    let graph = refusing_one_state(false);
    let mut memory = session(&graph);
    import(&mut memory, &[file("a.md", "First rule.")]);
    let theirs = publishes("scanner@a", file("a.md", "Third rule."), true);
    graph.lock().unwrap().other = Some(("insert MemoryRecord", 0, theirs));
    let entries = import(&mut memory, &[typed("project", "a.md", "Second rule.")]);
    assert_eq!(reasons(&entries), [None]);
    let (saved, history) = bodies(&mut memory);
    assert_eq!(saved, texts(&[("project", "Second rule.")]));
    assert_eq!(history, texts(&[("feedback", "Third rule.")]));
}

#[test]
fn a_flag_refused_by_the_precondition_decides_again_from_a_fresh_reading() {
    // The flag is the second state write for the same kind, the first otherwise.
    for (claude_type, count) in [("feedback", 1), ("project", 0)] {
        let graph = Arc::new(Mutex::new(Graph::default()));
        let mut memory = session(&graph);
        import(&mut memory, &[file("a.md", "First rule.")]);
        let theirs = publishes("scanner@a", file("a.md", "Third rule."), true);
        graph.lock().unwrap().other = Some(("saveMemoryState", count, theirs));
        let entries = import(&mut memory, &[typed(claude_type, "a.md", "Second rule.")]);
        assert_eq!(reasons(&entries), [None], "{claude_type}");
        let (saved, history) = bodies(&mut memory);
        assert_eq!(saved, texts(&[(claude_type, "Second rule.")]));
        // A changed kind leaves the original to the other writer, who replaced it.
        let mut kept = vec![("feedback", "Third rule.")];
        if claude_type == "feedback" {
            kept.push(("feedback", "First rule."));
        }
        assert_eq!(history, texts(&kept), "{claude_type}");
    }
}

#[test]
fn a_copy_is_flagged_when_the_original_changes_kind_meanwhile() {
    let graph = Arc::new(Mutex::new(Graph::default()));
    let mut memory = session(&graph);
    import(&mut memory, &[file("a.md", "First rule.")]);
    let theirs = reclassifies(typed("project", "a.md", "Third rule."));
    // The copy's own state write comes before its flag.
    graph.lock().unwrap().other = Some(("saveMemoryState", 1, theirs));
    let entries = import(&mut memory, &[file("a.md", "Second rule.")]);
    assert_eq!(reasons(&entries), [None]);
    let (saved, history) = bodies(&mut memory);
    assert_eq!(saved, texts(&[("feedback", "Second rule.")]));
    assert_eq!(
        history,
        texts(&[("feedback", "First rule."), ("project", "Third rule.")])
    );
}

#[test]
fn a_copy_that_cannot_be_flagged_is_named() {
    let graph = Arc::new(Mutex::new(Graph::default()));
    let mut memory = session(&graph);
    import(&mut memory, &[file("a.md", "First rule.")]);
    let slug = crate::io::revision_slug(&memory.recall("plangraph").unwrap().saved[0]);
    {
        let mut graph = graph.lock().unwrap();
        graph.skip = 1;
        graph.answer = Some(("saveMemoryState", 403, "{}"));
    }
    let entries = import(&mut memory, &[file("a.md", "Second rule.")]);
    let reason = format!(
        "UnflaggedCopy {{ slug: \"{slug}\", cause: Unverified }} \
         (write-flag: http-403, archive: not flagged)"
    );
    assert_eq!(reasons(&entries), [Some(reason.as_str())]);
    assert!(entries[0].transport_failure());
    let first = ("feedback", "First rule.");
    assert_eq!(bodies(&mut memory).0, texts(&[first, first]));
}

/// A graph where the feedback record of `a.md` is history of a project record.
fn with_history(memory: &mut Memory<Http>) -> String {
    let first = import(memory, &[file("a.md", "A rule.")]);
    let second = import(memory, &[typed("project", "a.md", "A decision.")]);
    assert_eq!(reasons(&second), [None]);
    first[0].receipt.clone().unwrap()
}

#[test]
fn a_restore_keeps_the_publication_receipt() {
    let graph = Arc::new(Mutex::new(Graph {
        no_op: true,
        ..Graph::default()
    }));
    let mut memory = session(&graph);
    let receipt = with_history(&mut memory);
    let restored = import(&mut memory, &[file("a.md", "A rule.")]);
    assert_eq!(reasons(&restored), [None]);
    assert_eq!(restored[0].receipt.as_deref(), Some(receipt.as_str()));
    assert_eq!(bodies(&mut memory).0, texts(&[("feedback", "A rule.")]));
}

#[test]
fn a_receipt_is_not_reused_for_other_content() {
    let graph = Arc::new(Mutex::new(Graph {
        no_op: true,
        ..Graph::default()
    }));
    let mut memory = session(&graph);
    let old = with_history(&mut memory);
    {
        // The flag of the decision passes; the state of the new record does not.
        let mut graph = graph.lock().unwrap();
        graph.skip = 1;
        graph.answer = Some(("saveMemoryState", 412, "{}"));
    }
    let files = [file("a.md", "B rule.")];
    assert!(import(&mut memory, &files)[0].transport_failure());
    let finished = import(&mut memory, &files);
    assert_eq!(reasons(&finished), [None]);
    assert_ne!(finished[0].receipt.as_deref(), Some(old.as_str()));
    assert_eq!(bodies(&mut memory).0, texts(&[("feedback", "B rule.")]));
}

#[test]
fn a_restore_keeps_what_arrived_after_its_reading() {
    let graph = Arc::new(Mutex::new(Graph {
        no_op: true,
        ..Graph::default()
    }));
    let mut memory = session(&graph);
    with_history(&mut memory);
    let theirs = publishes("scanner@a", file("a.md", "Their rule."), true);
    graph.lock().unwrap().other = Some(("insert MemoryRecord", 0, theirs));
    let restored = import(&mut memory, &[file("a.md", "A rule.")]);
    assert_eq!(reasons(&restored), [None]);
    let (saved, history) = bodies(&mut memory);
    assert_eq!(saved, texts(&[("feedback", "A rule.")]));
    assert_eq!(
        history,
        texts(&[("project", "A decision."), ("feedback", "Their rule.")])
    );
}

#[test]
fn a_failed_check_after_a_no_op_is_named() {
    let graph = refusing_one_state(true);
    let mut memory = session(&graph);
    let files = [file("a.md", "A rule.")];
    import(&mut memory, &files);
    {
        let mut graph = graph.lock().unwrap();
        // Two readings precede the check of the record.
        graph.skip = 2;
        graph.answer = Some(("memoryRecallRecords", 200, "{"));
    }
    assert_eq!(
        reasons(&import(&mut memory, &files)),
        [Some("Unverified (verify-record: not-json)")]
    );
}

#[test]
fn an_old_row_without_the_later_fields_is_unfinished_and_never_replaced() {
    let graph = Arc::new(Mutex::new(Graph::default()));
    let mut memory = session(&graph);
    import(&mut memory, &[file("b.md", "Other rule.")]);
    // It names another host, which will never finish it.
    let old = json!({"project":"plangraph","kind":"Rule","slug":"a","content":"Old.",
        "actor":"scanner@b"});
    graph.lock().unwrap().put(true, old.clone());
    assert_eq!(memory.recall("plangraph").unwrap().saved.len(), 1);
    for dry_run in [true, false] {
        let entry = attempt(&mut memory, "A rule.", dry_run);
        assert_eq!(entry.reason.as_deref(), Some("Refused(UnsupportedVersion)"));
    }
    assert!(graph.lock().unwrap().records.contains(&old));
    // Another kind is another record.
    let entries = import(&mut memory, &[typed("project", "a.md", "A decision.")]);
    assert_eq!(reasons(&entries), [None]);
    assert!(graph.lock().unwrap().records.contains(&old));
}

#[test]
fn an_old_row_at_the_revision_slug_is_never_written_over() {
    let graph = Arc::new(Mutex::new(Graph::default()));
    let mut memory = session(&graph);
    import(&mut memory, &[file("a.md", "First rule.")]);
    let slug = crate::io::revision_slug(&memory.recall("plangraph").unwrap().saved[0]);
    let old = json!({"project":"plangraph","kind":"Rule","slug":slug,"content":"Old."});
    graph.lock().unwrap().put(true, old);
    let before = graph.lock().unwrap().commit;
    for dry_run in [true, false] {
        let entry = attempt(&mut memory, "Second rule.", dry_run);
        assert_eq!(entry.reason.as_deref(), Some("Refused(UnsupportedVersion)"));
        assert!(!entry.supersedes);
    }
    assert_eq!(graph.lock().unwrap().commit, before);
}

#[test]
fn replacing_ones_own_unfinished_record_counts_as_a_supersession() {
    let graph = refusing_one_state(false);
    let mut memory = session(&graph);
    import(&mut memory, &[file("a.md", "First rule.")]);
    for dry_run in [true, false] {
        let entry = attempt(&mut memory, "Second rule.", dry_run);
        assert!(entry.supersedes, "dry_run={dry_run}");
    }
}
