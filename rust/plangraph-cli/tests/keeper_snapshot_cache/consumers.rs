//! Exercise the idle-head consumer contract through the fixture listener.
use super::{
    fixture::{private, Fixture},
    hooks::DEADLINE,
    test_python,
};
use pg_worker_core::test_process::{execute, Streams};
use pyo3::{prelude::*, types::PyCFunction};
use serde_json::{json, Value};
use std::{
    fs,
    net::{Ipv4Addr, TcpListener},
    path::Path,
    process::Command,
    time::Instant,
};

const TABLE: &str = "| ID | project | decision | by | why |\n|---|---|---|---|---|\n";

/// Compare idle and refreshed data, including live render and the independent decision input.
pub(super) fn exercise(f: &mut Fixture) {
    let root = f.root.path().to_owned();
    let path = |name: &str| root.join(name);
    let delivery = path("delivery");
    fs::create_dir(&delivery).unwrap();
    git(&delivery, &["init", "-q", "-b", "main"]);
    git(&delivery, &["remote", "add", "origin", "."]);
    f.configure(
        "repos",
        json!({"demo":{"path":delivery,"ref":"main","non_pr":true},
        "decisions":{"path":delivery,"ref":"main","non_pr":true}}),
    );
    let decisions = delivery.join("decisions.md");
    f.configure("decisions_file", json!(decisions));
    fs::write(
        &decisions,
        format!("{TABLE}| D-1 | demo | Initial decision text | operator | fixture |\n"),
    )
    .unwrap();
    git(&delivery, &["add", "decisions.md"]);
    git(&delivery, &["commit", "-qm", "Initial decision"]);
    Python::attach(|py| {
        let fleet = py.import("plangraph.fleet_snapshot").unwrap();
        let callback = PyCFunction::new_closure(py, None, None, |args, kwargs| {
            let py = args.py();
            let registry = kwargs.unwrap().get_item("registry")?.unwrap();
            py.import("builtins")?
                .call_method1("list", (registry,))
                .map(pyo3::Bound::unbind)
        })
        .unwrap();
        fleet.setattr("load_fleet", callback).unwrap();
    });
    f.start(30.0);
    f.seed(true);
    f.sql("INSERT INTO aliases(old_key,new_key) VALUES ('former:IMPORT','demo:Q-TASK');
        INSERT INTO evidence(key,epoch,kind,ref,verified,at) VALUES ('demo:Q-TASK',0,'decision','{\"id\":\"D-1\"}',1,'2023-11-14T22:13:20Z')");
    let captured = f.get("snapshot", "reader");
    assert_eq!(captured.status, 200);
    let graph = captured.json();
    assert_eq!(graph["decision_text"]["D-1"], "Initial decision text");
    assert_eq!(graph["aliases"]["former:IMPORT"], "demo:Q-TASK");
    assert_eq!(
        f.get("snapshot?open=1&blocks=decision_text", "reader")
            .json()["decision_text"],
        graph["decision_text"]
    );
    assert_eq!(
        f.get("snapshot?closed=1&blocks=decision_text", "reader")
            .json()["decision_text"],
        json!({})
    );
    assert!(!graph["activity"].as_array().unwrap().is_empty());
    f.publish().unwrap();
    let first_file = f.pair();
    let count = f.probes.captures.count();
    Python::attach(|py| {
        f.world
            .bind(py)
            .getattr("clock")
            .unwrap()
            .call_method1("advance", (32 * 86400,))
            .unwrap()
            .unbind()
    });
    fs::write(
        &decisions,
        // md_sync closes on a `Closes:` list only from a row decided by the router.
        format!("{TABLE}| D-1 | demo | Closes: demo:Q-TASK | router | fixture |\n"),
    )
    .unwrap();
    git(&delivery, &["add", "decisions.md"]);
    git(
        &delivery,
        &["commit", "-qm", "Delivered work\n\nPlan-Item: demo:Q-TASK"],
    );
    f.server(|server| {
        let py = server.py();
        let git = server
            .getattr("store")?
            .call_method1("_adapter", ("git",))?;
        let options = pyo3::types::PyDict::new(py);
        options.set_item("fresh", true)?;
        py.import("plangraph.keeper.context_sources")?
            .getattr("work_index")?
            .call((git, "demo"), Some(&options))
            .map(drop)
    });
    f.sql("INSERT INTO bus_hosts(host,node_id,key_id,health,updated_ts) VALUES ('fixture','fixture','fixture','healthy',1702764800)");
    assert_eq!(f.get("snapshot", "reader").body, captured.body);
    f.publish().unwrap();
    assert_eq!(f.pair(), first_file);

    let token = path("reader.token");
    private(&token, f.token("router"));
    let config = path("reader.json");
    private(&config, br#"{"snapshot":"absent-fallback.json"}"#);
    let questions = path("questions.md");
    let answers = path("answers.md");
    fs::write(&answers, "## 2023-11-14\n").unwrap();
    let cli = |args: &[&str], endpoint: &str| {
        let mut cmd = test_python::command();
        cmd.current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
            .args(args)
            .env("PG_CONFIG", &config)
            .env("PG_TOKEN_FILE", &token)
            .env("PG_URL", endpoint)
            .env_remove("PLANGRAPH_LIVE_AGENTS");
        execute(&cmd, Instant::now() + DEADLINE, Streams::Capture).unwrap()
    };
    let path_str = |path: &Path| path.to_str().unwrap().to_owned();
    let archive = cli(
        &[
            "tools/md_sync.py",
            "--archive-answers",
            "--apply",
            "--project",
            "demo",
            "--questions-out",
            &path_str(&questions),
            "--token-file",
            &path_str(&token),
        ],
        &f.endpoint,
    );
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    let archived = fs::read_to_string(&questions).unwrap();
    assert!(archived.contains("title Q-TASK"));
    let import = path("import.md");
    fs::write(
        &import,
        format!(
            "{archived}| 2 | Q-NEXT | ANSWER | Another question | Supply a decision | fixture |\n"
        ),
    )
    .unwrap();
    let plan = cli(
        &[
            "tools/md_sync.py",
            "--dry-run",
            "--questions",
            &path_str(&import),
            "--answers",
            &path_str(&answers),
            "--decisions",
            &path_str(&decisions),
            "--gate",
            "former:IMPORT",
            "--token-file",
            &path_str(&token),
        ],
        &f.endpoint,
    );
    assert!(
        plan.status.success(),
        "{}",
        String::from_utf8_lossy(&plan.stderr)
    );
    let report = String::from_utf8(plan.stdout).unwrap();
    assert!(report.contains("close_on_decision demo:Q-TASK"), "{report}");
    assert!(report.contains("create demo:Q-NEXT"), "{report}");

    let live = path("live.html");
    let closed = path("closed.html");
    let reply_count = f
        .journal
        .text()
        .matches("keeper: snapshot_serve_timing ")
        .count();
    let render = |output: &Path, endpoint: &str| {
        cli(
            &[
                "-m",
                "plangraph.keeper.cli",
                "render",
                "--cdn",
                "--out",
                &path_str(output),
            ],
            endpoint,
        )
    };
    let live_result = render(&live, &f.endpoint);
    assert!(
        live_result.status.success(),
        "{}",
        String::from_utf8_lossy(&live_result.stderr)
    );
    assert!(!String::from_utf8_lossy(&live_result.stderr).contains("READ-ONLY fallback"));
    let journal = f.journal.records("snapshot_serve_timing", reply_count + 1);
    assert!(
        journal[reply_count].contains("outcome=ok") && journal[reply_count].contains("cache=hit")
    );
    let page = fs::read_to_string(live).unwrap();
    let raw = page
        .split_once("id=\"snapshot-data\">")
        .unwrap()
        .1
        .split_once("</script>")
        .unwrap()
        .0;
    let logged: Value = serde_json::from_str(raw).unwrap();
    for key in ["head", "head_seq", "generated"] {
        assert_eq!(logged[key], graph[key]);
    }
    let local = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let unavailable = local.local_addr().unwrap();
    drop(local);
    assert!(!render(&closed, &format!("http://{unavailable}"))
        .status
        .success());
    assert!(!closed.exists());
    assert_eq!(f.probes.captures.count(), count);
    assert_stale_stamp(&graph);

    f.mutate(|store, router| {
        store
            .call_method1("set_priority", (router, "demo:Q-TASK", 8))
            .map(drop)
    });
    let refreshed = f.get("snapshot", "reader").json();
    assert_ne!(refreshed["head"], graph["head"]);
    assert_ne!(refreshed["generated"], graph["generated"]);
    assert_eq!(refreshed["decision_text"]["D-1"], "Closes: demo:Q-TASK");
    let task = |graph: &Value| {
        graph["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["key"] == "demo:Q-TASK")
            .unwrap()["merged_on_default"]
            .as_bool()
    };
    assert_ne!(task(&graph), Some(true));
    assert_eq!(task(&refreshed), Some(true));
    assert!(refreshed["activity"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| !graph["activity"].as_array().unwrap().contains(item)));
    f.publish().unwrap();
    let file: Value = serde_json::from_slice(&f.pair().0).unwrap();
    assert_eq!(file["fleet"][0]["host"], "fixture");
    assert!(f.probes.captures.count() > count);
}

/// Call the shipped page formatter at a fixture time beyond the stale threshold.
fn assert_stale_stamp(graph: &Value) {
    let stamp = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src/plangraph/web/page_stamp.js");
    let mut cmd = Command::new("node");
    cmd.args(["-e", "const s=require(process.argv[1]).Stamp;const t=process.argv[2];if(!s.format('fixture',t,1,'head',Date.parse(t)+960000).stale)process.exit(1)"])
        .arg(stamp).arg(graph["generated"].as_str().unwrap());
    let result = execute(&cmd, Instant::now() + DEADLINE, Streams::Capture).unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

/// Create synthetic delivery history without changing Git configuration.
fn git(repo: &Path, args: &[&str]) {
    let mut cmd = Command::new("git");
    cmd.current_dir(repo)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
        ])
        .args(args);
    let result = execute(&cmd, Instant::now() + DEADLINE, Streams::Capture).unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}
