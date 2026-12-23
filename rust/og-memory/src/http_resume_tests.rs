//! A stopped run leaves only the graph behind: what has to be finished, and
//! which receipt still counts, is read from it.
use super::*;

#[path = "http_sweep_tests.rs"]
mod sweep;

/// The graph answers the state write after `skip` others with `status`.
fn refuse_state(graph: &Mutex<Graph>, skip: usize, status: u16) {
    let mut graph = graph.lock().unwrap();
    graph.skip = skip;
    graph.answer = Some(("saveMemoryState", status, "{}"));
}

#[test]
fn a_copy_left_by_a_stopped_run_is_flagged_by_the_retry() {
    // Meanwhile another writer changes the kind, or only the content.
    for change in ["project", "feedback"] {
        let graph = Arc::new(Mutex::new(Graph::default()));
        let mut memory = session(&graph);
        import(&mut memory, &[file("a.md", "First rule.")]);
        let slug = crate::io::revision_slug(&memory.recall("plangraph").unwrap().saved[0]);
        let files = [file("a.md", "Second rule.")];
        // The run ends with the copy saved and not flagged.
        refuse_state(&graph, 1, 403);
        import(&mut memory, &files);
        let other = typed(change, "a.md", "Third rule.");
        let other = if change == "project" {
            reclassifies(other)
        } else {
            publishes("scanner@a", other, true)
        };
        other(&mut graph.lock().unwrap());
        let mut memory = session(&graph);
        refuse_state(&graph, 0, 403);
        let named = format!("UnflaggedCopy {{ slug: \"{slug}\",");
        let refused = import(&mut memory, &files);
        let reason = refused[0].reason.as_deref().unwrap();
        assert!(reason.starts_with(&named), "{change}: {reason}");
        assert_eq!(reasons(&import(&mut memory, &files)), [None]);
        let current = texts(&[("feedback", "Second rule.")]);
        assert_eq!(bodies(&mut memory).0, current, "{change}");
    }
}

#[test]
fn an_unfinished_record_without_an_actor_is_finished_by_scan_and_retry() {
    let caps = crate::http::capabilities();
    let mut own = crate::tests::fact();
    (own.project, own.slug, own.actor) = ("plangraph".into(), "a".into(), String::new());
    // A scan of a file of the same kind or another, or the same remember again.
    for scan in [Some("project"), Some("feedback"), None] {
        let graph = refusing_one_state(false);
        let mut memory = session(&graph);
        assert!(memory.remember("plangraph", &own, &caps).is_err());
        let current = if let Some(claude_type) = scan {
            let entries = import(&mut memory, &[typed(claude_type, "a.md", "New.")]);
            assert_eq!(reasons(&entries), [None], "{claude_type}");
            texts(&[(claude_type, "New.")])
        } else {
            memory.remember("plangraph", &own, &caps).unwrap();
            vec![own.content.clone()]
        };
        assert_eq!(bodies(&mut memory).0, current, "{scan:?}");
    }
}

#[test]
fn new_content_never_takes_the_receipt_of_the_old() {
    for (is_released, no_op) in [(false, false), (false, true), (true, false), (true, true)] {
        let graph = Arc::new(Mutex::new(Graph {
            no_op,
            ..Graph::default()
        }));
        let mut memory = session(&graph);
        let first = import(&mut memory, &[file("a.md", "First rule.")]);
        let old = first[0].receipt.clone().unwrap();
        if is_released {
            released(&graph);
        }
        // The copy and its flag come first.
        refuse_state(&graph, 2, 412);
        let files = [file("a.md", "Second rule.")];
        assert!(import(&mut memory, &files)[0].transport_failure());
        let kept = (vec![], texts(&[("feedback", "First rule.")]));
        assert_eq!(bodies(&mut memory), kept, "{is_released} {no_op}");
        let retried = import(&mut memory, &files);
        assert_eq!(reasons(&retried), [None]);
        assert_ne!(retried[0].receipt, Some(old));
        let current = texts(&[("feedback", "Second rule.")]);
        assert_eq!(bodies(&mut memory).0, current);
    }
}

fn remembered(slug: &str, content: &str) -> crate::Envelope {
    let mut e = crate::tests::fact();
    (e.project, e.slug, e.content) = ("plangraph".into(), slug.into(), content.into());
    e
}

fn remember(memory: &mut Memory<Http>, e: &crate::Envelope) -> Result<(), String> {
    let saved = memory.remember("plangraph", e, &crate::http::capabilities());
    saved.map(drop).map_err(|error| format!("{error:?}"))
}

/// The current facts and the ones without a confirmed state, as `slug actor path`.
fn seen(memory: &mut Memory<Http>) -> [Vec<String>; 2] {
    let recall = memory.recall("plangraph").unwrap();
    [recall.saved, recall.unfinished].map(|facts| {
        let mut all: Vec<_> = facts
            .into_iter()
            .map(|f| format!("{} {} {}", f.slug, f.actor, f.source.path))
            .collect();
        all.sort();
        all
    })
}

#[test]
fn a_receipt_confirms_only_the_whole_record_it_was_made_for() {
    for field in ["path", "actor"] {
        let graph = Arc::new(Mutex::new(Graph::default()));
        let mut memory = session(&graph);
        let first = remembered("a", "A rule.");
        remember(&mut memory, &first).unwrap();
        let mut next = first.clone();
        match field {
            "path" => next.source.path = "other.md".into(),
            _ => next.actor = "other".into(),
        }
        // The copy, its flag and then the state of the changed record.
        refuse_state(&graph, 2, 403);
        assert!(remember(&mut memory, &next).is_err());
        let line = format!("a {} {}", next.actor, next.source.path);
        assert_eq!(seen(&mut memory), [vec![], vec![line.clone()]], "{field}");
        remember(&mut memory, &next).unwrap();
        assert_eq!(seen(&mut memory), [vec![line], vec![]], "{field}");
    }
}

/// The stored receipts as a released version wrote them: the commit alone.
fn released(graph: &Mutex<Graph>) {
    for state in &mut graph.lock().unwrap().states {
        let text = state["receiptJson"].as_str().unwrap();
        let mut receipt: Value = serde_json::from_str(text).unwrap();
        let receipt = receipt.as_object_mut().unwrap();
        receipt.remove("fact_version");
        receipt.remove("content_hash");
        state["receiptJson"] = json!(receipt).to_string().into();
    }
}

#[test]
fn a_released_receipt_is_not_confirmed_until_the_same_fact_is_remembered() {
    let graph = Arc::new(Mutex::new(Graph::default()));
    let mut memory = session(&graph);
    let first = remembered("a", "A rule.");
    let mut next = first.clone();
    next.kind = "Rule".into();
    remember(&mut memory, &first).unwrap();
    remember(&mut memory, &next).unwrap();
    released(&graph);
    let line = "a builder notes.md".to_owned();
    let both = vec![line.clone(), line.clone()];
    assert_eq!(seen(&mut memory), [vec![], both]);
    let history = graph.lock().unwrap().states[0].clone();
    assert_eq!(history["superseded"], true);
    remember(&mut memory, &next).unwrap();
    // The history record keeps its flag and is not written again.
    assert_eq!(seen(&mut memory), [vec![line.clone()], vec![line]]);
    assert!(graph.lock().unwrap().states.contains(&history));
}

#[test]
fn a_reclassification_stopped_at_any_state_write_is_finished_by_the_next_scan() {
    for (skip, status) in [(0, 403), (1, 403), (0, 412), (1, 412)] {
        let graph = refusing_one_state(false);
        let mut memory = session(&graph);
        let mut own = remembered("a", "A rule.");
        own.actor = String::new();
        assert!(remember(&mut memory, &own).is_err());
        let files = [file("a.md", "New.")];
        refuse_state(&graph, skip, status);
        import(&mut memory, &files);
        import(&mut memory, &files);
        let last = import(&mut memory, &files);
        assert_eq!(reasons(&last), [None], "{skip} {status}");
        let current = texts(&[("feedback", "New.")]);
        assert_eq!(bodies(&mut memory).0, current, "{skip} {status}");
    }
}

#[test]
fn a_left_copy_is_flagged_before_the_original_is_accepted_again() {
    for scan in [false, true] {
        let graph = Arc::new(Mutex::new(Graph::default()));
        let mut memory = session(&graph);
        import(&mut memory, &[file("a.md", "First rule.")]);
        let original = memory.recall("plangraph").unwrap().saved.remove(0);
        // The update ends with the copy saved and not flagged.
        refuse_state(&graph, 1, 403);
        import(&mut memory, &[file("a.md", "Second rule.")]);
        assert_eq!(bodies(&mut memory).0.len(), 2);
        if scan {
            let entries = import(&mut memory, &[file("a.md", "First rule.")]);
            assert_eq!(reasons(&entries), [None]);
        } else {
            remember(&mut memory, &original).unwrap();
        }
        let current = texts(&[("feedback", "First rule.")]);
        assert_eq!(bodies(&mut memory).0, current, "{scan}");
    }
}

#[test]
fn an_unmarked_record_at_our_copys_name_is_named_and_never_flagged() {
    let graph = Arc::new(Mutex::new(Graph::default()));
    let mut memory = session(&graph);
    let one = remembered("same-first-twenty-six-chars-one", "One.");
    let two = remembered("same-first-twenty-six-chars-two", "One.");
    // The other key's copy stays unflagged under its own name.
    remember(&mut memory, &two).unwrap();
    let mut changed = two.clone();
    changed.content = "Two, changed.".into();
    refuse_state(&graph, 1, 403);
    assert!(remember(&mut memory, &changed).is_err());
    remember(&mut memory, &one).unwrap();
    assert_eq!(memory.recall("plangraph").unwrap().saved.len(), 3);
    // An ordinary fact at the very name a copy of ours would have.
    let mut ordinary = one.clone();
    ordinary.slug = crate::io::revision_slug(&one);
    remember(&mut memory, &ordinary).unwrap();
    let current = seen(&mut memory);
    let commit = graph.lock().unwrap().commit;
    let named = format!(
        "UnprovenCopy {{ slug: \"{}\", copy: \"{}\" }}",
        one.slug, ordinary.slug
    );
    assert_eq!(remember(&mut memory, &one), Err(named));
    assert_eq!(graph.lock().unwrap().commit, commit);
    assert_eq!(seen(&mut memory), current);
}

#[test]
fn new_content_at_a_released_history_key_never_takes_its_flag() {
    let graph = Arc::new(Mutex::new(Graph::default()));
    let mut memory = session(&graph);
    let first = remembered("a", "A decision.");
    let mut rule = first.clone();
    rule.kind = "Rule".into();
    remember(&mut memory, &first).unwrap();
    remember(&mut memory, &rule).unwrap();
    released(&graph);
    // The state write that follows the new record fails.
    let refused: Change = Box::new(|graph| graph.answer = Some(("saveMemoryState", 403, "{}")));
    graph.lock().unwrap().other = Some(("insert MemoryRecord", 0, refused));
    let mut next = first.clone();
    next.content = "A new decision.".into();
    assert!(remember(&mut memory, &next).is_err());
    let records = graph.lock().unwrap().records.clone();
    let theirs = [typed("project", "a.md", "Theirs.")];
    let entries = import_as(&mut memory, "scanner@b", &theirs);
    assert_eq!(reasons(&entries), [Some("AwaitingUnfinishedRecord")]);
    assert_eq!(graph.lock().unwrap().records, records);
}

#[test]
fn keys_with_one_prefix_keep_an_archive_each_with_the_original_path() {
    let graph = Arc::new(Mutex::new(Graph::default()));
    let mut memory = session(&graph);
    let keys = ["one", "two"].map(|n| format!("same-first-twenty-six-chars-{n}"));
    for slug in &keys {
        let mut e = remembered(slug, "Same.");
        remember(&mut memory, &e).unwrap();
        e.content = "Changed.".into();
        remember(&mut memory, &e).unwrap();
    }
    let history = memory.recall("plangraph").unwrap().superseded;
    assert_eq!(history.len(), 2, "{history:?}");
    for copy in &history {
        assert_eq!(
            (copy.content.as_str(), copy.source.path.as_str()),
            ("Same.", "notes.md")
        );
    }
    // The receipt of each copy names its original.
    let graph = graph.lock().unwrap();
    let mut named: Vec<_> = graph
        .states
        .iter()
        .filter_map(|state| {
            let receipt: Value = serde_json::from_str(state["receiptJson"].as_str()?).ok()?;
            receipt["revision_of"]["slug"].as_str().map(str::to_owned)
        })
        .collect();
    named.sort();
    assert_eq!(named, keys);
}

#[test]
fn a_copy_saved_under_the_released_name_is_not_written_again() {
    let graph = Arc::new(Mutex::new(Graph::default()));
    let mut memory = session(&graph);
    let first = remembered("a", "A rule.");
    remember(&mut memory, &first).unwrap();
    let parts = ["Decision", "A rule.", "h1"].join("\0");
    let suffix = &crate::memory_file::content_hash(parts.as_bytes())[..8];
    let old = format!("a-rev-{suffix}");
    let copy = {
        let mut graph = graph.lock().unwrap();
        let mut copy = graph.records[0].clone();
        copy["slug"] = old.clone().into();
        graph.put(true, copy.clone());
        let mut state = graph.states[0].clone();
        state["slug"] = old.clone().into();
        state["superseded"] = json!(true);
        graph.put(false, state);
        copy
    };
    released(&graph);
    let mut next = first.clone();
    next.content = "A changed rule.".into();
    remember(&mut memory, &next).unwrap();
    let graph = graph.lock().unwrap();
    assert_eq!(graph.records.len(), 2);
    assert!(graph.records.contains(&copy));
}

#[test]
fn a_dry_run_and_a_write_answer_one_reading_alike() {
    let graph = Arc::new(Mutex::new(Graph::default()));
    let mut memory = session(&graph);
    import(&mut memory, &[file("a.md", "A rule.")]);
    let mut ordinary = memory.recall("plangraph").unwrap().saved.remove(0);
    ordinary.slug = crate::io::revision_slug(&ordinary);
    remember(&mut memory, &ordinary).unwrap();
    let answers = [true, false].map(|dry_run| {
        let entry = attempt(&mut memory, "A rule.", dry_run);
        let reason = entry.reason.clone();
        let mut manifest = crate::manifest::Manifest::new("import", "scanner@a", 0);
        manifest.projects.push(crate::manifest::ProjectReport {
            dir: "d".into(),
            project: None,
            entries: vec![entry],
            excluded: vec![],
        });
        manifest.finish(1);
        (reason, manifest.exit_code())
    });
    assert_eq!(answers[0], answers[1]);
    assert!(answers[0]
        .0
        .as_deref()
        .unwrap()
        .starts_with("UnprovenCopy "));
    assert_eq!(answers[0].1, 1);
}
