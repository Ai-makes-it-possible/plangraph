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
    // `released`: the first receipt was stored without version and content hash.
    for (released, no_op) in [(false, false), (false, true), (true, false), (true, true)] {
        let graph = Arc::new(Mutex::new(Graph {
            no_op,
            ..Graph::default()
        }));
        let mut memory = session(&graph);
        let first = import(&mut memory, &[file("a.md", "First rule.")]);
        let old = first[0].receipt.clone().unwrap();
        if released {
            for state in &mut graph.lock().unwrap().states {
                let text = state["receiptJson"].as_str().unwrap();
                let mut receipt: Value = serde_json::from_str(text).unwrap();
                let receipt = receipt.as_object_mut().unwrap();
                receipt.remove("fact_version");
                receipt.remove("content_hash");
                state["receiptJson"] = json!(receipt).to_string().into();
            }
        }
        // The copy, its flag and, once for a released receipt, its binding come first.
        refuse_state(&graph, if released { 3 } else { 2 }, 412);
        let files = [file("a.md", "Second rule.")];
        assert!(import(&mut memory, &files)[0].transport_failure());
        let kept = (vec![], texts(&[("feedback", "First rule.")]));
        assert_eq!(bodies(&mut memory), kept, "{released} {no_op}");
        let retried = import(&mut memory, &files);
        assert_eq!(reasons(&retried), [None]);
        assert_ne!(retried[0].receipt, Some(old));
        let current = texts(&[("feedback", "Second rule.")]);
        assert_eq!(bodies(&mut memory).0, current);
    }
}
