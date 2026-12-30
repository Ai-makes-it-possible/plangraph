use super::*;
use serde_json::json;

/// Mixed-version pages retain a stable branch join and shed path-shaped labels.
#[test]
fn resource_history_harness_projects_legacy_paths_and_turn_evidence() {
    let branch = "codex/batch-sync/home/user";
    let page = Page::read(&json!({"complete":true,"records":[{
        "id":session_tag("fixture"),"started":20,"last":30,"turn_ended":30,
        "branch":branch,"model":"home/user","item":"fixture:/home/user","role":"implement"
    }]}))
    .unwrap();
    let row = &page.records[0];
    assert!(page.coverage.complete);
    assert_eq!(row.branch, branch_tag(branch));
    let tag = "batch-id:19de52fa65d8b511.c7d63fc994f0be9f.7874f7b5f93b3ab9.c269f12a4cccc725";
    assert_eq!(row.branch.as_deref(), Some(tag));
    assert_eq!(crate::redact::redact(tag), tag);
    assert!(row.model.is_none() && row.item.is_none());
    assert_eq!(row.role.as_deref(), Some("implement"));
    assert_eq!(row.turn_ended, Some(30));
    assert_eq!(row.closed_at(31), None);
    let encoded = json!(page);
    assert!(!encoded.to_string().contains("home/user"));
    assert_eq!(Page::read(&encoded).unwrap().records[0].branch, row.branch);
    for invalid in [tag.replace('.', ""), format!("{tag}/home/user")] {
        assert!(branch_identity(&invalid).is_none());
    }
    for suspect in [
        "home/user",
        "/home/user",
        r"C:\fixture\private",
        "gpt-fixture[home/user]",
        "anthropic/home",
    ] {
        assert_eq!(model_name(suspect), None, "{suspect}");
    }
    let model = "anthropic/claude-sonnet-5[fast]";
    assert_eq!(model_name(model).as_deref(), Some(model));
}

/// Loading and rewriting an older private inbox removes clear branch paths.
#[test]
fn resource_history_harness_normalizes_a_stored_legacy_inbox() {
    let fixture = tempfile::tempdir().unwrap();
    let path = fixture.path().join("inbox.json");
    let id = session_tag("fixture legacy inbox");
    let branch = "codex/batch-sync/home/user";
    let data = json!({"hosts":{},"updated":100,"rows":{(&id):{
        "host":"fixture","observed":100,"writer_seen":true,
        "session":{"id":id,"started":20,"last":30,"branch":branch,"role":"implement",
            "model":"home/user","item":"fixture:/home/user","tokens":{
                "input":4,"cached_input":0,"cache_creation":0,"output":2,"reasoning":0,"total":6
            }}
    }}});
    std::fs::write(&path, data.to_string()).unwrap();
    let state = Inbox::load(&path).unwrap();
    let read = &state.rows[&id];
    assert_eq!(read.session.branch, branch_tag(branch));
    assert!(read.session.model.is_none() && read.session.item.is_none());
    assert!(read.writer_seen);
    assert_eq!(read.session.tokens.unwrap().total, 6);
    Inbox::record(&path, &[], 120).unwrap();
    assert!(!std::fs::read_to_string(&path)
        .unwrap()
        .contains("home/user"));
}

/// The public helper selects an entire cumulative packet, preferring latest on equal totals.
#[test]
fn resource_history_harness_best_tokens_keeps_the_cumulative_contract() {
    let select: fn(Option<Tokens>, Option<Tokens>) -> Option<Tokens> =
        crate::resource_history::harness::best_tokens;
    let previous = Tokens {
        input: 70,
        output: 30,
        total: 100,
        ..Tokens::default()
    };
    let latest = Tokens {
        input: 80,
        output: 20,
        total: 100,
        ..Tokens::default()
    };
    let smaller = Tokens {
        input: 20,
        output: 10,
        total: 30,
        ..Tokens::default()
    };
    assert_eq!(select(None, None), None);
    assert_eq!(select(None, Some(previous)), Some(previous));
    assert_eq!(select(Some(latest), None), Some(latest));
    assert_eq!(select(Some(smaller), Some(previous)), Some(previous));
    assert_eq!(select(Some(latest), Some(smaller)), Some(latest));
    assert_eq!(select(Some(latest), Some(previous)), Some(latest));
    assert_eq!(select(Some(previous), Some(latest)), Some(previous));
}

/// Receipt order and equal receipt times cannot move usage to an older copy.
#[test]
fn resource_history_harness_prefers_fresh_transcript_evidence() {
    let page = |last, role: &str| Page {
        records: vec![Session {
            id: session_tag("fixture"),
            last: Some(last),
            model: Some("anthropic/claude-sonnet-5[fast]".into()),
            role: Some(role.into()),
            tokens: Some(Tokens {
                total: last as u64,
                ..Tokens::default()
            }),
            ..Session::default()
        }],
        ..Page::default()
    };
    for reverse in [false, true] {
        let mut inbox = Inbox::default();
        let mut reports = [
            ("fresh", page(300, "routing"), 300),
            (
                "old",
                page(100, "implement"),
                if reverse { 300 } else { 400 },
            ),
        ];
        if reverse {
            reports.reverse();
        }
        for (host, page, receipt) in reports {
            inbox.receive(host, true, Page::read(&json!(page)), receipt);
        }
        let row = &inbox.rows[&session_tag("fixture")];
        assert_eq!(row.host, "fresh");
        assert_eq!(row.session.last, Some(300));
        assert_eq!(row.session.tokens.unwrap().total, 300);
        assert_eq!(row.session.role.as_deref(), Some("routing"));
        assert_eq!(
            row.session.model.as_deref(),
            Some("anthropic/claude-sonnet-5[fast]")
        );
        assert!(row.writer_seen);
    }
}

/// New transcript metadata can arrive before all its cumulative counters have been read.
#[test]
fn resource_history_harness_keeps_usage_across_partial_observations() {
    let id = session_tag("fixture partial");
    let mut inbox = Inbox::default();
    let counted = Tokens {
        input: 500,
        output: 100,
        total: 600,
        ..Tokens::default()
    };
    let partial = Tokens {
        input: 300,
        output: 100,
        total: 400,
        ..Tokens::default()
    };
    let revised = Tokens {
        input: 450,
        output: 150,
        total: 600,
        ..Tokens::default()
    };
    for (host, last, pending, model, tokens, expected, expected_model) in [
        (
            "original",
            300,
            false,
            "fixture-original",
            Some(counted),
            counted,
            "fixture-original",
        ),
        (
            "partial",
            301,
            true,
            "fixture-partial",
            Some(partial),
            counted,
            "fixture-original",
        ),
        (
            "metadata",
            302,
            true,
            "fixture-metadata",
            None,
            counted,
            "fixture-original",
        ),
        (
            "finished",
            303,
            false,
            "fixture-finished",
            Some(revised),
            revised,
            "fixture-finished",
        ),
    ] {
        inbox.receive(
            host,
            true,
            Some(Page {
                records: vec![Session {
                    id: id.clone(),
                    last: Some(last),
                    scan_pending: pending,
                    model: Some(model.into()),
                    tokens,
                    ..Session::default()
                }],
                ..Page::default()
            }),
            last,
        );
        let row = &inbox.rows[&id];
        assert_eq!(row.host, host);
        assert_eq!(row.session.last, Some(last));
        assert_eq!(row.session.scan_pending, pending);
        assert_eq!(row.session.tokens, Some(expected));
        assert_eq!(row.session.model.as_deref(), Some(expected_model));
    }
}

/// A recorded attribution correction can arrive with less transcript evidence.
#[test]
fn resource_history_harness_merges_recorded_roles_separately() {
    let id = session_tag("fixture correction");
    let mut inbox = Inbox::default();
    let mut receive = |host, last, role: &str, role_at| {
        inbox.receive(
            host,
            true,
            Some(Page {
                records: vec![Session {
                    id: id.clone(),
                    role: Some(role.into()),
                    role_at,
                    last: Some(last),
                    tokens: Some(Tokens {
                        total: last as u64,
                        ..Tokens::default()
                    }),
                    ..Session::default()
                }],
                ..Page::default()
            }),
            300,
        );
    };
    receive("new", 300, "implement", None);
    receive("old", 200, "review", Some(210_000));
    let row = &inbox.rows[&id];
    assert_eq!(row.host, "new");
    assert_eq!(row.session.role.as_deref(), Some("review"));
    assert_eq!(row.session.last, Some(300));
    assert_eq!(row.session.tokens.unwrap().total, 300);
    assert!(!row.writer_seen);
}

/// An idle, unclosed session of either harness eventually becomes usable.
#[test]
fn resource_history_harness_settles_after_inactivity() {
    for claude in [false, true] {
        let row = Session {
            last: Some(20),
            claude,
            ..Session::default()
        };
        assert_eq!(row.closed_at(20 + super::super::HOUR - 1), None);
        assert_eq!(row.closed_at(20 + super::super::HOUR), Some(20));
    }
    let row = Session {
        last: Some(30),
        ended: Some(20),
        ..Session::default()
    };
    assert_eq!(row.closed_at(30), None);
}

/// A broken private inbox can be rebuilt from new bounded host pages.
#[test]
fn resource_history_harness_recovers_an_invalid_inbox() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("inbox.json");
    std::fs::write(&path, b"{").unwrap();
    let host = json!({"host":"fixture","readable":true,(SOURCE):{"complete":true,"records":[{
        "id":session_tag("fixture"), "role":"plan-order", "last":20
    }]}});
    Inbox::record(&path, &[host.clone()], 30).unwrap();
    let recovered = Inbox::load(&path).unwrap();
    assert_eq!(
        recovered.hosts["fixture"].reason.as_deref(),
        Some("inbox_rebuilt")
    );
    assert_eq!(
        recovered.rows[&session_tag("fixture")]
            .session
            .role
            .as_deref(),
        Some("plan-order")
    );
    Inbox::record(&path, &[host], 31).unwrap();
    assert!(Inbox::load(&path).unwrap().hosts["fixture"].complete);
}
