//! A stopped run leaves only the graph behind: what has to be finished, and
//! which receipt still counts, is read from it.
use super::*;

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
fn another_keys_copy_is_named_and_never_flagged() {
    let graph = Arc::new(Mutex::new(Graph::default()));
    let mut memory = session(&graph);
    let one = remembered("same-first-twenty-six-chars-one", "One.");
    let two = remembered("same-first-twenty-six-chars-two", "Two.");
    remember(&mut memory, &two).unwrap();
    let copy = crate::io::revision_slug(&two);
    let mut changed = two.clone();
    changed.content = "Two, changed.".into();
    refuse_state(&graph, 1, 403);
    assert!(remember(&mut memory, &changed).is_err());
    let current = seen(&mut memory);
    let commit = graph.lock().unwrap().commit;
    let named = format!(
        "UnprovenCopy {{ slug: \"{}\", copy: \"{copy}\" }}",
        one.slug
    );
    assert_eq!(remember(&mut memory, &one), Err(named));
    assert_eq!(graph.lock().unwrap().commit, commit);
    assert_eq!(seen(&mut memory), current);
    // Its own key settles it.
    remember(&mut memory, &two).unwrap();
    remember(&mut memory, &one).unwrap();
}

#[test]
fn a_scan_reads_a_file_again_after_a_failed_update_even_at_its_saved_text() {
    use crate::claude_dir::tests::{project, TempDir};
    let root = TempDir::new("sync-left-copy");
    let projects = root.0.join("projects");
    let first = String::from_utf8(file("a.md", "First rule.").1).unwrap();
    let dir = project(&projects, "/srv/code/plangraph", &[("a.md", &first)]);
    let cfg = crate::sync::Config {
        root: projects,
        state: root.0.join("state"),
        actor: "scanner@a".into(),
        home: "/srv".into(),
    };
    std::fs::create_dir_all(&cfg.state).unwrap();
    crate::sync::set_enabled(&cfg.state, true).unwrap();
    let graph = Arc::new(Mutex::new(Graph::default()));
    let mut memory = session(&graph);
    let caps = crate::http::capabilities();
    let mut scan = |text: &str| {
        std::fs::write(dir.join("memory/a.md"), text).unwrap();
        crate::sync::run(&mut memory, &caps, &cfg, || 1000).unwrap();
        bodies(&mut memory).0
    };
    assert_eq!(scan(&first).len(), 1);
    // The update ends with the copy saved and not flagged.
    refuse_state(&graph, 1, 403);
    let second = String::from_utf8(file("a.md", "Second rule.").1).unwrap();
    assert_eq!(scan(&second).len(), 2);
    assert_eq!(scan(&first), std::slice::from_ref(&first));
}
