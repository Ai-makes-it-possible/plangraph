//! Exercise live-size reads and authoritative closes against a delayed local origin.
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

const LOG: &str = "router/docs/decisions-log.md";
/// Longer than any cold read, so a read that waits for the origin exceeds it.
const FETCH_DELAY: Duration = Duration::from_secs(5);

struct Remote {
    origin: PathBuf,
    checkout: PathBuf,
}

impl Remote {
    fn new(f: &Fixture, log: &str) -> Self {
        let origin = f.root.path().join("origin");
        let checkout = f.root.path().join("decisions");
        fs::create_dir(&origin).unwrap();
        git(&origin, &["init", "--initial-branch=main"]);
        let result = Self { origin, checkout };
        result.publish(log);
        git(f.root.path(), &["clone", "origin", "decisions"]);
        result
    }

    fn publish(&self, log: &str) -> String {
        let path = self.origin.join(LOG);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, log).unwrap();
        git(&self.origin, &["add", LOG]);
        git(&self.origin, &["commit", "-m", "Fixture decision"]);
        git(&self.origin, &["rev-parse", "HEAD"])
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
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

/// Distinguish empty, open and unknown lanes in a 5,001-branch checkout.
pub(crate) fn keeper_show_lists_lanes_in_a_large_checkout() {
    const CASES: [(&str, Option<&[&str]>); 4] = [
        ("demo:NO-LANE", Some(&[])),
        ("demo:HAS-LANE", Some(&["zz/has-lane"])),
        ("demo:INVALID-LANE", None),
        ("demo:CAPPED-LANES", None),
    ];
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "--initial-branch=main"]);
    git(repo, &["commit", "--allow-empty", "-m", "Main"]);
    let main = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["commit", "--allow-empty", "-m", "Lane"]);
    let lane = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["update-ref", "refs/heads/main", &main]);
    let mut refs: String = (0..4_993)
        .map(|n| format!("{main} refs/heads/filler/{n:04}\n"))
        .collect();
    for n in 0..5 {
        refs.push_str(&format!("{lane} refs/heads/aa/capped-lanes/{n}\n"));
    }
    refs.push_str(&format!("{lane} refs/heads/zz/has-lane\n"));
    refs.push_str(&format!("{lane} refs/heads/zz/invalid-lane+capped-lanes\n"));
    fs::write(repo.join(".git/packed-refs"), refs).unwrap();
    assert_eq!(
        git(repo, &["for-each-ref", "refs/heads"]).lines().count(),
        5_001
    );

    let repos = json!({"demo":{"path":repo,"ref":"refs/heads/main"}});
    // The production store's lane lookup only needs Git, so exercise it even without PostgreSQL.
    Python::attach(|py| -> PyResult<()> {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
        py.import("sys")?
            .getattr("path")?
            .call_method1("insert", (0, source.to_str().unwrap()))?;
        let repos = py
            .import("json")?
            .call_method1("loads", (repos.to_string(),))?;
        let git = py
            .import("plangraph.keeper.evidence_git")?
            .call_method1("GitAdapter", (repos,))?;
        let ctx = pyo3::types::PyDict::new(py);
        ctx.set_item("git", &git)?;
        let args = pyo3::types::PyDict::new(py);
        args.set_item("ctx", ctx)?;
        let store = py
            .import("plangraph.keeper.store")?
            .getattr("Store")?
            .call((py.None(),), Some(&args))?;
        let item = |key: &str| -> PyResult<_> {
            let item = pyo3::types::PyDict::new(py);
            item.set_item("key", key)?;
            item.set_item("project", "demo")?;
            item.set_item("_close_head", &main)?;
            Ok(item)
        };
        let lanes = |key: &str| -> PyResult<Option<Vec<String>>> {
            let work = store.call_method1("_work", (item(key)?, false, true))?;
            work.get_item("lanes")?.extract()
        };
        for (key, expected) in CASES {
            assert_eq!(
                lanes(key)?,
                expected.map(|names| names.iter().map(ToString::to_string).collect()),
                "{key}"
            );
        }
        let invalid = item("demo:INVALID-LANE")?;
        let refusals = [
            store.call_method1("_merged_work_commits", (&invalid,)),
            store.call_method1("_merged_open_prs_checked", (&invalid, "D-1", &main, 0)),
        ];
        for refusal in refusals {
            let error = refusal.unwrap_err();
            assert_eq!(
                error.value(py).getattr("code")?.extract::<String>()?,
                "evidence_unverified"
            );
            assert_eq!(
                error.value(py).getattr("msg")?.extract::<String>()?,
                "unmerged_work_or_lanes_unknown"
            );
        }

        let run = git.getattr("_run")?.unbind();
        let fail_listing = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
            let run = run.bind(args.py());
            let command = args.get_item(1)?.extract::<Vec<String>>()?;
            if command.first().is_some_and(|arg| arg == "for-each-ref") {
                return run
                    .call1((
                        args.get_item(0)?,
                        ["for-each-ref", "--fixture-invalid-option"],
                    ))
                    .map(Bound::unbind);
            }
            run.call(args, kwargs).map(Bound::unbind)
        })?;
        git.setattr("_run", fail_listing)?;
        assert_eq!(lanes("demo:NO-LANE")?, None, "failed ref listing");
        Ok(())
    })
    .unwrap();

    run(
        concat!(
            module_path!(),
            "::keeper_show_lists_lanes_in_a_large_checkout"
        ),
        |f| {
            f.configure("repos", repos);
            f.start(10.0);
            f.mutate(|store, router| {
                let py = store.py();
                let defn = py.import("keeper_util")?.getattr("defn")?;
                let options = pyo3::types::PyDict::new(py);
                options.set_item("kind", "goal")?;
                let children = CASES.map(|(key, _)| key.split_once(':').unwrap().1);
                let mut items = children
                    .into_iter()
                    .map(|key| defn.call1((key,)))
                    .collect::<PyResult<Vec<_>>>()?;
                let goal = defn.call(("GOAL", children), Some(&options))?;
                items.push(goal);
                store.call_method1("create_items", (router, items))?;
                Ok(())
            });
            for (key, lanes) in CASES {
                let reply = f.get(&format!("show/{key}?fmt=json"), "reader");
                assert_eq!(reply.status, 200, "{key}: {}", reply.json());
                assert_eq!(reply.json()["work_exists"]["lanes"], json!(lanes), "{key}");
            }
        },
    );
}

fn delay_fetches() -> Arc<AtomicUsize> {
    let count = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&count);
    Python::attach(|py| -> PyResult<()> {
        let subprocess = py.import("subprocess")?;
        let run = subprocess.getattr("run")?.unbind();
        let slow = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
            let py = args.py();
            if args.get_item(0)?.extract::<Vec<String>>().is_ok_and(|cmd| {
                cmd.first().is_some_and(|program| program == "git")
                    && cmd.iter().skip(1).any(|arg| arg == "fetch")
            }) {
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

case!(keeper_live_reads_do_not_wait_for_origin, |f| {
    super::read_profile::seed(f);
    let text = fs::read_to_string(f.root.path().join("decisions.md")).unwrap();
    let remote = Remote::new(f, &text);
    git(f.root.path(), &["clone", "origin", "demo"]);
    f.configure(
        "repos",
        json!({
            "decisions":{"path":remote.checkout,"ref":"origin/main"},
            "demo":{"path":f.root.path().join("demo"),"ref":"origin/main"}
        }),
    );
    f.configure("decisions_file", json!(remote.checkout.join(LOG)));
    f.configure("reap_interval", json!(3600));
    let fetches = delay_fetches();
    f.start(10.0);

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
        fetches.load(Ordering::SeqCst) >= 2,
        "the decision and work-index origins must both be exercised"
    );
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
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let reply = f.get("show/demo:CLOSE?fmt=json", "reader");
        assert_eq!(reply.status, 200);
        if reply.decisions_commit.as_deref() == Some(&head)
            && reply
                .decisions_status
                .as_deref()
                .is_some_and(|status| status.starts_with("current;"))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the background refresh never published {head}"
        );
        thread::sleep(Duration::from_millis(20));
    }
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
