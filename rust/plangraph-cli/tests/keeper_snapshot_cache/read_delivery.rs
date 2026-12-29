//! Verify ready's delivery uncertainty and the separate claim authority over HTTP.
use super::{
    read_origin::{create_ready, git, git_delivery, wait_for_delivery, Remote, LOG},
    run,
};
use pyo3::{prelude::*, types::PyCFunction};
use serde_json::{json, Value};
use std::{
    fs,
    sync::{mpsc, Mutex},
    thread,
    time::{Duration, Instant},
};

case!(
    keeper_ready_withholds_rows_for_a_cold_second_repository,
    |f| {
        let remote = Remote::new(f, "| D-1 | demo | Fixture decision |\n");
        let home = f.root.path().join("demo");
        fs::create_dir(&home).unwrap();
        git(&home, &["init", "--initial-branch=main"]);
        git(&home, &["commit", "--allow-empty", "-m", "Main"]);
        let delivery = git_delivery(&remote.origin, "demo:DELIVERED");
        f.configure(
            "repos",
            json!({
                "demo":{"path":home,"ref":"refs/heads/main"},
                "secondary":{"path":remote.checkout,"ref":"origin/main"}
            }),
        );
        f.configure("decisions_file", json!(remote.checkout.join(LOG)));
        f.configure("reap_interval", json!(3600));
        f.start(10.0);
        create_ready(
            f,
            "DELIVERED",
            "The delivery exists only in the second repository.",
        );

        let (started, entered) = mpsc::channel();
        let (release, paused) = mpsc::channel();
        let pause = Mutex::new(Some(paused));
        let (failed, published) = mpsc::channel();
        let (recover, retry_paused) = mpsc::channel();
        let retry_pause = Mutex::new(Some(retry_paused));
        f.mutate(|store, _| {
            let py = store.py();
            let sources = py.import("plangraph.keeper.context_sources")?;
            let work_index = sources.getattr("work_index")?;
            let git = store.call_method1("_adapter", ("git",))?;
            let warm = work_index.call1((&git, "demo"))?;
            assert!(!warm.get_item("stale")?.is_truthy()?);
            let work_index = work_index.unbind();
            let watch = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
                let py = args.py();
                if args.get_item(1)?.extract::<String>()? == "secondary" {
                    let paused = pause.lock().unwrap().take();
                    if let Some(paused) = paused {
                        started.send(()).unwrap();
                        py.detach(move || paused.recv_timeout(Duration::from_secs(30)))
                            .map_err(|err| {
                                pyo3::exceptions::PyRuntimeError::new_err(err.to_string())
                            })?;
                        let old = work_index.bind(py).call(args, kwargs)?;
                        old.set_item("stale", true)?;
                        old.set_item("origin_stale", true)?;
                        old.set_item("reason", "origin fetch failed or timed out")?;
                        failed.send(()).unwrap();
                        return Ok(old.unbind());
                    }
                    let retry_paused = retry_pause.lock().unwrap().take();
                    if let Some(retry_paused) = retry_paused {
                        py.detach(move || retry_paused.recv_timeout(Duration::from_secs(30)))
                            .map_err(|err| {
                                pyo3::exceptions::PyRuntimeError::new_err(err.to_string())
                            })?;
                    }
                }
                work_index.bind(py).call(args, kwargs).map(Bound::unbind)
            })?;
            sources.setattr("work_index", watch)
        });

        let reply = f.get("ready?fmt=json", "reader");
        assert_eq!(reply.status, 200);
        entered.recv_timeout(Duration::from_secs(10)).unwrap();
        let ready = reply.json();
        assert!(!contains(&ready["items"], "demo:DELIVERED"));
        let unknown = ready["unknown"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["key"] == "demo:DELIVERED")
            .unwrap();
        assert_eq!(unknown["ready_status"], "unknown");
        assert!(unknown["work_index"]["reason"]
            .as_str()
            .unwrap()
            .contains("secondary"));
        release.send(()).unwrap();
        published.recv_timeout(Duration::from_secs(10)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let ready = f.get("ready?fmt=json", "reader").json();
            assert!(!contains(&ready["items"], "demo:DELIVERED"));
            let row = ready["unknown"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["key"] == "demo:DELIVERED")
                .unwrap();
            let reason = row["work_index"]["reason"].as_str().unwrap();
            if reason.contains("secondary") && reason.contains("origin fetch failed") {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "first scan failure missing: {reason}"
            );
            thread::sleep(Duration::from_millis(20));
        }
        recover.send(()).unwrap();
        wait_for_delivery(f, &delivery);
    }
);

case!(keeper_claim_refuses_a_just_superseded_decision, |f| {
    let initial = "| D-1 | demo | Original premise |\n";
    let remote = Remote::new(f, initial);
    f.configure("decisions_file", json!(remote.checkout.join(LOG)));
    f.configure("reap_interval", json!(3600));
    f.start(10.0);
    create_ready(f, "PREMISE", "This work depends on D-1.");

    let before = f.get("ready?fmt=json", "reader");
    assert!(contains(&before.json()["items"], "demo:PREMISE"));
    remote.publish(&format!("{initial}| D-2 | demo | Supersedes D-1 |\n"));
    let after = f.get("ready?fmt=json", "reader");
    assert!(contains(&after.json()["items"], "demo:PREMISE"));
    assert_eq!(before.decisions_commit, after.decisions_commit);
    let mut reply = super::hooks::http_agent()
        .post(format!("{}/v1/claim", f.endpoint))
        .header("Authorization", format!("Bearer {}", f.token("workerA")))
        .header("Content-Type", "application/json")
        .send(br#"{"key":"demo:PREMISE"}"#.as_slice())
        .unwrap();
    assert_eq!(reply.status().as_u16(), 400);
    let body: Value = serde_json::from_slice(&reply.body_mut().read_to_vec().unwrap()).unwrap();
    assert_eq!(body["error"], "bad_state");
    assert!(
        body["msg"]
            .as_str()
            .unwrap()
            .contains("premise D-1 superseded by D-2"),
        "{body}"
    );
});

/// Determine which ready partition contains the named item.
fn contains(rows: &Value, key: &str) -> bool {
    rows.as_array().unwrap().iter().any(|row| row["key"] == key)
}
