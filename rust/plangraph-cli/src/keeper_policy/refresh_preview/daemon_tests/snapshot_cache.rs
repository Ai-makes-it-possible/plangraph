//! Snapshot generation, projection and publication regressions.
use crate::keeper_policy::refresh_preview::python::snapshot_cache::{cache, views};
use serde_json::json;

/// A stale observation can never replace an already observed newer head.
#[test]
fn keeper_snapshot_cache_advances_on_committed_head() {
    let cache = cache::Cache::default();
    let old = cache::Head(0, None);
    let new = cache::Head(1, Some("committed".into()));
    let cache::Admission::Build(build) = cache.admit(&old) else {
        panic!("empty head must elect a builder");
    };
    assert!(matches!(cache.admit(&old), cache::Admission::Wait(_)));
    assert!(matches!(cache.admit(&new), cache::Admission::Wait(_)));
    assert!(matches!(cache.admit(&old), cache::Admission::Stale));
    drop(build);
    assert!(matches!(cache.admit(&new), cache::Admission::Build(_)));
    assert!(matches!(
        cache.admit(&cache::Head(1, Some("fork".into()))),
        cache::Admission::Lineage
    ));
}

/// Field projection preserves keys and provides an explicit absent delivery flag.
#[test]
fn keeper_snapshot_cache_serves_s1_projections() {
    keeper_snapshot_cache_bounds_views();
    let graph = json!({"head_seq": 1, "items": [
        {"key":"demo:A", "state":"open", "evidence":[{"kind":"decision","ref":{"id":"D-1"}}]},
        {"key":"demo:B", "state":"done", "evidence":[{"kind":"decision","ref":{"id":"D-2"}}]}
    ], "decision_text":{"D-1":"keep","D-2":"drop"}, "activity":[], "aliases":{}, "progress":{}});
    let filter = json!({"open":1,"closed":null,"since":null,
                        "fields":["merged_on_default"],"blocks":["items","decision_text"]});
    let view = views::project(&graph, &filter);
    assert_eq!(
        view["items"],
        json!([{"key":"demo:A","merged_on_default":false}])
    );
    assert_eq!(view["decision_text"], json!({"D-1":"keep"}));
    assert_eq!(view["filter"]["total"], 1);
    assert!(view.get("activity").is_none());
}

use super::test_interpreter;
#[path = "snapshot_cache/fixture.rs"]
mod fixture;
use fixture::{path_text, Fixture, TimingCapture};
use serde_json::Value;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// Provide a minimal immutable generation to exercise identity and eviction.
fn generation(head: cache::Head) -> cache::Generation {
    cache::Generation {
        head,
        graph: json!({}),
        body: b"{}".to_vec(),
        file: b"{}".to_vec(),
        signature: None,
        views: views::Views::default(),
    }
}

/// Elect one builder across concurrent admissions and replace the old retained generation.
#[test]
fn keeper_snapshot_cache_coalesces_one_head() {
    let cache = cache::Cache::default();
    let head = cache::Head(0, None);
    let cache::Admission::Build(builder) = cache.admit(&head) else {
        panic!()
    };
    std::thread::scope(|scope| {
        let (waiting, admitted) = std::sync::mpsc::sync_channel(0);
        let cache = &cache;
        let head = &head;
        let follower = scope.spawn(move || {
            let cache::Admission::Wait(flight) = cache.admit(head) else {
                panic!()
            };
            waiting.send(()).unwrap();
            assert_eq!(
                flight.wait(Some(Instant::now() + Duration::from_secs(5))),
                Some(true)
            );
            cache.completed(head).unwrap()
        });
        admitted.recv_timeout(Duration::from_secs(5)).unwrap();
        let old = builder.finish(generation(head.clone()));
        assert!(Arc::ptr_eq(&old, &follower.join().unwrap()));
        let prior = Arc::downgrade(&old);
        let next = cache::Head(1, Some("next".into()));
        let cache::Admission::Build(builder) = cache.admit(&next) else {
            panic!()
        };
        builder.finish(generation(next));
        assert!(cache.completed(&head).is_none());
        assert_eq!(old.body, b"{}");
        drop(old);
        assert!(prior.upgrade().is_none());
    });
}

/// Drop in-flight work after a failure, notify its followers and retry the same key.
#[test]
fn keeper_snapshot_cache_retries_failed_generations() {
    let cache = cache::Cache::default();
    let head = cache::Head(0, None);
    let cache::Admission::Build(builder) = cache.admit(&head) else {
        panic!()
    };
    let cache::Admission::Wait(flight) = cache.admit(&head) else {
        panic!()
    };
    drop(builder);
    assert_eq!(flight.wait(Some(Instant::now())), Some(false));
    assert!(matches!(cache.admit(&head), cache::Admission::Build(_)));
}

/// Enforce both derived-body budgets and coalesce one key while it is encoding.
fn keeper_snapshot_cache_bounds_views() {
    use views::View;
    let views = views::Views::default();
    let insert = |key: &str, data: Arc<[u8]>| {
        let View::Build(builder) = views.get(key) else {
            panic!("unexpected cached view")
        };
        let View::Wait(follower) = views.get(key) else {
            panic!("duplicate encoder elected")
        };
        let result = views.finish(key.into(), builder.clone(), Ok(data)).unwrap();
        assert!(Arc::ptr_eq(&builder, &follower));
        assert!(Arc::ptr_eq(
            &result,
            &follower.wait(Instant::now()).unwrap().unwrap()
        ));
    };
    for index in 0..64 {
        insert(&index.to_string(), Arc::from([0]));
    }
    assert!(matches!(views.get("0"), View::Hit(_)));
    insert("next", Arc::from([0]));
    assert!(matches!(views.get("1"), View::Build(_)));
    assert!(matches!(views.get("0"), View::Hit(_)));
    let body: Arc<[u8]> = Arc::from(vec![0; 33 * 1024 * 1024]);
    insert("large-one", Arc::clone(&body));
    insert("large-two", body);
    assert!(matches!(views.get("large-one"), View::Build(_)));
    assert!(matches!(views.get("large-two"), View::Hit(_)));
}

/// Check previous-release HTTP and signed-file byte equality at a fixed head.
#[test]
fn keeper_snapshot_cache_keeps_file_lifecycle() {
    let Some(py) = test_interpreter(module_path!(), "keeper_snapshot_cache_keeps_file_lifecycle")
    else {
        return;
    };
    let fixture = Fixture::new(&py, true);
    fixture.seed(false);
    fixture.write();
    let baseline = fixture.pair();
    let base_http = fixture.get("snapshot", "reader");
    let ready_before = fixture.get("ready?fmt=json&all=1", "reader");
    py.bind_snapshot_cache().unwrap();
    fixture.write();
    assert_eq!(fixture.pair(), baseline);
    assert_eq!(fixture.get("snapshot", "reader"), base_http);
    assert_eq!(fixture.get("snapshot", "reader"), base_http);
    let ready_after = fixture.get("ready?fmt=json&all=1", "reader");
    assert_eq!(ready_before, ready_after);
    let count = |body: &[u8]| {
        serde_json::from_slice::<Value>(body).unwrap()["items"]
            .as_array()
            .unwrap()
            .len()
    };
    assert_eq!((count(&ready_before.1), count(&ready_after.1)), (1, 1));
    std::fs::remove_file(fixture.root.path().join("plan.snapshot.json.sig")).unwrap();
    fixture.write();
    assert_eq!(fixture.pair(), baseline);
    let public = fixture.root.path().join("snapshot.pub");
    let body = fixture.root.path().join("plan.snapshot.json");
    py.module("plangraph.keeper.snapshot_io")
        .unwrap()
        .method(
            "read_snapshot",
            &[&path_text(&py, &body), &path_text(&py, &public)],
        )
        .unwrap();
}

/// A warmed body cannot bypass current authentication.
#[test]
fn keeper_snapshot_cache_checks_permissions_on_hits() {
    let Some(py) = test_interpreter(
        module_path!(),
        "keeper_snapshot_cache_checks_permissions_on_hits",
    ) else {
        return;
    };
    let fixture = Fixture::new(&py, false);
    py.bind_snapshot_cache().unwrap();
    assert_eq!(fixture.get("snapshot", "reader").0, 200);
    let auth = py.module("plangraph.keeper.auth").unwrap();
    auth.method(
        "revoke",
        &[
            &fixture.world.attr("conn").unwrap(),
            &py.text("reader").unwrap(),
        ],
    )
    .unwrap();
    let (status, body) = fixture.get("snapshot", "reader");
    assert_eq!(status, 401);
    let refused: Value = serde_json::from_slice(&body).unwrap();
    assert!(refused.get("items").is_none());
}

/// Verify filtered and warm HTTP requests through the installed native dispatch seam.
#[test]
fn keeper_snapshot_cache_reports_per_call_cost() {
    let Some(py) = test_interpreter(
        module_path!(),
        "keeper_snapshot_cache_reports_per_call_cost",
    ) else {
        return;
    };
    let fixture = Fixture::new(&py, false);
    py.bind_snapshot_cache().unwrap();
    let timing = TimingCapture::start();
    let cold = fixture.get("snapshot", "reader");
    assert_eq!(cold.0, 200);
    assert_eq!(fixture.get("snapshot", "reader"), cold);
    let filtered = fixture.get("snapshot?open=1&blocks=items", "reader");
    assert_eq!(filtered.0, 200);
    assert_eq!(
        fixture.get("snapshot?open=1&blocks=items", "reader"),
        filtered
    );
    let invalid = fixture.get("snapshot?open=1&open=private", "reader");
    assert_eq!(invalid.0, 400);
    assert_eq!(
        serde_json::from_slice::<Value>(&invalid.1).unwrap()["msg"],
        "open"
    );
    fixture.write();
    let log = timing.text();
    drop(timing);
    let lines: Vec<_> = log
        .lines()
        .filter(|line| line.starts_with("keeper: snapshot_serve_timing "))
        .collect();
    assert_eq!(lines.len(), 5, "{log}");
    assert!(lines[0].contains("cache=build"));
    for line in [lines[1], lines[3]] {
        assert!(line.contains("build_ms=0 encode_ms=0"), "{line}");
    }
    for (line, bytes) in lines.iter().zip([
        cold.1.len(),
        cold.1.len(),
        filtered.1.len(),
        filtered.1.len(),
        invalid.1.len(),
    ]) {
        assert!(line.ends_with(&format!("bytes={bytes}")), "{line}");
    }
    assert!(lines[4].contains("outcome=invalid"));
    assert!(!lines.iter().any(|line| line.contains("private")));
    assert_eq!(log.matches("keeper: snapshot_file_timing ").count(), 1);
}

/// Idle capture timestamps stay stable across live reads.
#[test]
fn keeper_snapshot_cache_keeps_idle_consumers_coherent() {
    let Some(py) = test_interpreter(
        module_path!(),
        "keeper_snapshot_cache_keeps_idle_consumers_coherent",
    ) else {
        return;
    };
    let fixture = Fixture::new(&py, false);
    py.bind_snapshot_cache().unwrap();
    fixture.seed(true);
    let cold = fixture.get("snapshot", "reader");
    assert_eq!(cold.0, 200);
    fixture
        .world
        .attr("clock")
        .unwrap()
        .method("advance", &[&py.int(901).unwrap()])
        .unwrap();
    assert_eq!(fixture.get("snapshot", "reader"), cold);
    fixture.idle_consumers(&serde_json::from_slice(&cold.1).unwrap());
}
