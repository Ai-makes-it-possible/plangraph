//! Exercise live-size reads and authoritative closes against a delayed local origin.
mod lanes;
pub(crate) use lanes::keeper_show_lists_lanes_in_a_large_checkout;

use super::fixture::{create_with_goal, run, Fixture};
use pyo3::{prelude::*, types::PyCFunction};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

pub(super) const LOG: &str = "router/docs/decisions-log.md";
/// Longer than any cold read, so a read that waits for the origin exceeds it.
const FETCH_DELAY: Duration = Duration::from_secs(5);

pub(super) struct Remote {
    pub(super) origin: PathBuf,
    pub(super) checkout: PathBuf,
}

impl Remote {
    pub(super) fn new(f: &Fixture, log: &str) -> Self {
        let origin = f.root.path().join("origin");
        let checkout = f.root.path().join("decisions");
        fs::create_dir(&origin).unwrap();
        git(&origin, &["init", "--initial-branch=main"]);
        let result = Self { origin, checkout };
        result.publish(log);
        git(f.root.path(), &["clone", "origin", "decisions"]);
        result
    }

    pub(super) fn publish(&self, log: &str) -> String {
        let path = self.origin.join(LOG);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, log).unwrap();
        git(&self.origin, &["add", LOG]);
        git(&self.origin, &["commit", "-m", "Fixture decision"]);
        git(&self.origin, &["rev-parse", "HEAD"])
    }
}

pub(super) fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// Observe and delay the demo collector's origin fetch in isolation.
fn delay_demo_fetches(repo: PathBuf) -> Arc<AtomicUsize> {
    let count = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&count);
    Python::attach(|py| -> PyResult<()> {
        let subprocess = py.import("subprocess")?;
        let run = subprocess.getattr("run")?.unbind();
        let slow = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
            let py = args.py();
            if kwargs
                .and_then(|kw| kw.get_item("cwd").ok().flatten())
                .and_then(|cwd| cwd.extract::<PathBuf>().ok())
                .as_ref()
                == Some(&repo)
                && args.get_item(0)?.extract::<Vec<String>>().is_ok_and(|cmd| {
                    cmd.first().is_some_and(|program| program == "git")
                        && cmd.iter().skip(1).any(|arg| arg == "fetch")
                })
            {
                observed.fetch_add(1, Ordering::SeqCst);
                py.detach(|| thread::sleep(FETCH_DELAY));
            }
            run.bind(py).call(args, kwargs).map(Bound::unbind)
        })?;
        subprocess.setattr("run", slow)
    })
    .unwrap();
    count
}

case!(keeper_live_reads_with_a_delayed_work_index_fetch, |f| {
    super::read_profile::seed(f);
    let text = fs::read_to_string(f.root.path().join("decisions.md")).unwrap();
    let remote = Remote::new(f, &text);
    git(f.root.path(), &["clone", "origin", "demo"]);
    let delivery = git_delivery(&remote.origin, "demo:DELIVERED");
    let demo = f.root.path().join("demo");
    f.configure(
        "repos",
        json!({
            "decisions":{"path":remote.checkout,"ref":"origin/main"},
            "demo":{"path":demo,"ref":"origin/main"}
        }),
    );
    f.configure("decisions_file", json!(remote.checkout.join(LOG)));
    f.configure("reap_interval", json!(3600));
    let fetches = delay_demo_fetches(demo);
    f.start(10.0);
    create_ready(
        f,
        "DELIVERED",
        "The delivery is indexed by the demo collector.",
    );

    let routes = [
        "ready",
        "ready?fmt=json",
        "show/demo:K2",
        "show/demo:K3170?fmt=json",
    ];
    let mut samples = routes.map(|_| Vec::new());
    for _ in 0..25 {
        for (route, values) in routes.iter().zip(&mut samples) {
            let start = Instant::now();
            let reply = f.get(route, "reader");
            values.push(start.elapsed());
            assert_eq!(
                reply.status,
                200,
                "{route}: {}",
                String::from_utf8_lossy(&reply.body)
            );
        }
    }
    assert!(
        fetches.load(Ordering::SeqCst) >= 1,
        "the demo origin must be fetched"
    );
    wait_for_delivery(f, &delivery);
    let final_reply = f.get("show/demo:K1?fmt=json", "reader");
    assert_eq!(final_reply.status, 200);
    let head = git(&remote.origin, &["rev-parse", "HEAD"]);
    assert_eq!(final_reply.decisions_commit.as_deref(), Some(head.as_str()));
    assert!(final_reply.json()["linked_decisions"]
        .as_array()
        .unwrap()
        .contains(&json!("D-1")));
    for (route, values) in routes.into_iter().zip(&mut samples) {
        assert!(values[0] < FETCH_DELAY, "{route} cold: {:?}", values[0]);
        values.sort_unstable();
        println!(
            "KEEPER_READ_ORIGIN {route} p95_ms={}",
            values[23].as_millis()
        );
        assert!(
            values.iter().all(|value| *value < FETCH_DELAY),
            "{route} waited for the origin"
        );
        // The latency goal belongs to the profile run, on a computer without other load.
        assert!(
            std::env::var_os("PG_KEEPER_READ_PROFILE").is_none()
                || values[23] < Duration::from_secs(1),
            "{route} p95: {:?}",
            values[23]
        );
    }
});

/// Write a qualified delivery after cloning the fixture's repositories.
pub(super) fn git_delivery(origin: &Path, key: &str) -> String {
    fs::write(origin.join("delivery.txt"), "Fixture delivery\n").unwrap();
    git(origin, &["add", "delivery.txt"]);
    git(
        origin,
        &[
            "commit",
            "-m",
            "Deliver fixture",
            "-m",
            &format!("Plan-Item: {key}"),
        ],
    );
    git(origin, &["rev-parse", "HEAD"])
}

/// Add an open row that would be claimable without its delivery or a retired premise.
pub(super) fn create_ready(f: &Fixture, id: &str, description: &str) {
    f.mutate(|store, router| {
        let py = store.py();
        let options = pyo3::types::PyDict::new(py);
        options.set_item("description", description)?;
        let item = py
            .import("keeper_util")?
            .getattr("defn")?
            .call((id,), Some(&options))?;
        create_with_goal(store, router, id, item)
    });
}

/// Require ready to name the exact delivery discovered by the collector.
pub(super) fn wait_for_delivery(f: &Fixture, sha: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let ready = f.get("ready?fmt=json&include_merged=1", "reader").json();
        if ready["needs_reconcile"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| {
                row["key"] == "demo:DELIVERED"
                    && row["merged_on_default"] == true
                    && row["context"]["work_exists"]["commits"][0]["sha"] == sha
            })
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "ready did not find delivery {sha}"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

fn close(f: &Fixture, key: &str, decision: &str) -> (u16, Value) {
    let request = super::hooks::http_agent()
        .post(format!("{}/v1/close_on_decision", f.endpoint))
        .header("Authorization", format!("Bearer {}", f.token("router")))
        .header("Content-Type", "application/json");
    let mut response = request
        .send(
            json!({"key":key,"decision_ref":decision})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    let status = response.status().as_u16();
    let body = response.body_mut().read_to_vec().unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

fn prepare_close(f: &mut Fixture, text: &str) -> Remote {
    let remote = Remote::new(f, text);
    f.configure(
        "repos",
        json!({"decisions":{"path":remote.checkout,"ref":"origin/main"}}),
    );
    f.configure("decisions_file", json!(remote.checkout.join(LOG)));
    f.configure("reap_interval", json!(3600));
    f.start(10.0);
    f.mutate(|store, router| {
        let py = store.py();
        let opts = pyo3::types::PyDict::new(py);
        opts.set_item("review_tier", "none")?;
        opts.set_item("evidence_kinds", ["decision"])?;
        let item = py
            .import("keeper_util")?
            .getattr("defn")?
            .call(("CLOSE",), Some(&opts))?;
        create_with_goal(store, router, "CLOSE", item)?;
        let worker = f.world.bind(py).call_method1("p", ("workerA",))?;
        store.call_method1("claim", (worker, "demo:CLOSE"))?;
        Ok(())
    });
    f.sql(
        "INSERT INTO evidence(key,epoch,kind,ref,verified,detail,at)
        SELECT key,epoch,'decision','{\"id\":\"D-5024\"}',1,'fixture','2023-11-14T00:00:00Z'
        FROM items WHERE key='demo:CLOSE'",
    );
    let head = git(&remote.origin, &["rev-parse", "HEAD"]);
    let reply = f.get("show/demo:CLOSE?fmt=json", "reader");
    assert_eq!(reply.status, 200);
    assert_eq!(reply.decisions_commit.as_deref(), Some(head.as_str()));
    assert!(reply.decisions_status.unwrap().starts_with("current;"));
    remote
}

case!(keeper_close_fetches_past_the_last_read_head, |f| {
    let remote = prepare_close(f, "| D-1 | demo | Previous decision |\n");
    let fresh = remote
        .publish("| D-1 | demo | Previous decision |\n| D-5024 | demo | CLOSE demo:CLOSE |\n");
    let (status, result) = close(f, "demo:CLOSE", "D-5024");
    assert_eq!(status, 200, "{result}");
    assert_eq!(result["decision_commit_sha"], fresh);
    assert_eq!(result["state"], "done");
});

case!(keeper_close_refuses_a_failed_fresh_fetch, |f| {
    let remote = prepare_close(f, "| D-5024 | demo | CLOSE demo:CLOSE |\n");
    fs::rename(&remote.origin, f.root.path().join("unavailable")).unwrap();
    let (status, result) = close(f, "demo:CLOSE", "D-5024");
    assert_ne!(status, 200, "{result}");
    assert_eq!(result["error"], "evidence_unverified");
    assert_eq!(result["msg"], "decisions origin/main fetch failed");
    let reply = f.get("show/demo:CLOSE?fmt=json", "reader");
    assert_eq!(reply.json()["state"], "claimed");
    assert!(reply.decisions_commit.is_some());
});
