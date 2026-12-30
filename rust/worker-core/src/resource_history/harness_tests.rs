use super::*;
use serde_json::json;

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
            model: Some("fixture/model[fast]".into()),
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
        assert_eq!(row.session.model.as_deref(), Some("fixture/model[fast]"));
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
