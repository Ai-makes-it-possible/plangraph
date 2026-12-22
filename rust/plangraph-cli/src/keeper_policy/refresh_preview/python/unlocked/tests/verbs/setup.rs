//! Items, landings and local services that let each writing verb reach its handler.
use super::super::super::super::{
    batch::{invoke, method},
    MethodDef, Object, Raw,
};
use super::super::fixture::{item, Keeper, DECISIONS};
use super::super::git;
use serde_json::{json, Value};
use std::{fs, io::Write, os::unix::fs::OpenOptionsExt, path::Path};

static GITHUB: MethodDef = method(c"test_github_reply", github);

/// A GitHub that has no pull request until asked to open one, with no check run yet. It notes
/// each request and announces the connection the real one would open.
unsafe extern "C" fn github(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        let verb = py.decode(&args.tuple_at(0)?)?;
        let url = py.decode(&args.tuple_at(1)?)?;
        data.tuple_at(1)?.method("append", &[&args.tuple_at(0)?])?;
        py.module("sys")?
            .method("audit", &[&py.text("socket.connect")?])?;
        let (status, reply) = if verb == "POST" {
            let head = data.tuple_at(0)?;
            let pull = json!({"number": 1, "html_url": "local", "state": "open",
                              "head": {"sha": py.decode(&head)?}});
            (201, pull)
        } else if url.contains("check-runs") {
            (200, json!({"total_count": 0, "check_runs": []}))
        } else {
            (200, json!([]))
        };
        let status = py.int(status)?;
        py.arguments(&[&status, &py.json(&reply)?]).map(Some)
    })
}

/// What the table refers to after the setup.
pub(super) struct Fixtures<'py> {
    /// The phase branch of `demo:P`.
    pub(super) branch: String,
    /// The HTTP methods the fake GitHub received.
    pub(super) requests: Object<'py>,
}

/// A two-commit pull request: a commit with `trailer`, merged as GitHub merges it.
fn merge(code: &Path, number: u32, trailer: &str) -> String {
    let branch = format!("pull-{number}");
    git(code, &["checkout", "-q", "-b", &branch]);
    let message = format!("work {number}\n\n{trailer}");
    git(code, &["commit", "--allow-empty", "-qm", &message]);
    let head = git(code, &["rev-parse", "HEAD"]);
    git(code, &["checkout", "-q", "main"]);
    let subject = format!("Merge pull request #{number} from fixture/{branch}");
    git(code, &["merge", "--no-ff", "-qm", &subject, &branch]);
    git(code, &["push", "-q", "origin", "main"]);
    head
}

fn private_file(path: &Path, text: &str) {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
}

pub(super) fn prepare<'py>(keeper: &Keeper<'py>) -> Fixtures<'py> {
    let py = keeper.py;
    let dir = keeper.root.path();
    let (code, decisions) = (dir.join("code"), dir.join("decisions"));
    let token = dir.join("token");
    private_file(&token, "fixture\n");
    let token = token.to_str().unwrap();
    let environ = py.module("os").unwrap().attr("environ").unwrap();
    for (name, value) in [
        ("PG_PHASE_REPO_ROOT", code.to_str().unwrap()),
        ("PG_PHASE_GITHUB_REPO", "owner/fixture"),
        ("PG_PHASE_GITHUB_TOKEN_FILE", token),
        // Nothing listens on the discard port: each client connects and is refused.
        ("PLANGRAPH_TEMPORAL_HTTP", "http://127.0.0.1:9"),
        ("PG_SEMAPHORE_URL", "http://127.0.0.1:9"),
        ("PG_SEMAPHORE_TOKEN_FILE", token),
        ("PG_SEMAPHORE_PROJECTS", "1"),
    ] {
        environ
            .method(
                "__setitem__",
                &[&py.text(name).unwrap(), &py.text(value).unwrap()],
            )
            .unwrap();
    }
    let requests = py.module("builtins").unwrap().method("list", &[]).unwrap();
    let data = py
        .arguments(&[&py.text(&keeper.sha).unwrap(), &requests])
        .unwrap();
    py.module("plangraph.planner.github_adapter")
        .unwrap()
        .set(
            "_default_opener",
            &py.scoped_callable(&GITHUB, &data).unwrap(),
        )
        .unwrap();
    let branch = py
        .module("plangraph.planner.phase_finish")
        .unwrap()
        .method("phase_branch", &[&py.text("demo:P").unwrap()])
        .unwrap();
    let branch = py.decode(&branch).unwrap();
    git(&code, &["branch", &branch, &keeper.sha]);

    let items: Vec<Value> = ["H", "J", "K", "L", "M", "N", "O", "Q", "R", "S", "T"]
        .into_iter()
        .map(|id| {
            let mut item = item(id);
            item["under"] = json!("demo:GOAL");
            if matches!(id, "K" | "M" | "T") {
                item["review_tier"] = json!("none");
                item["evidence_kinds"] = json!(["decision"]);
            }
            if id == "K" {
                item["kind"] = json!("question");
            }
            if id == "L" {
                item["review_tier"] = json!("high");
            }
            item
        })
        .collect();
    keeper.run("create_items", "router", &[&py.json(&items).unwrap()]);
    for key in ["demo:L", "demo:M", "demo:N", "demo:R", "demo:T"] {
        keeper.claim("l1", key);
    }
    for key in ["demo:O", "demo:Q"] {
        keeper.claim("worker", key);
    }
    let reviewed = merge(&code, 7, "Plan-Item: demo:R");
    merge(&code, 8, "Plan-Item-Part: demo:G");
    let log = decisions.join("router/docs/decisions-log.md");
    let go = format!("| D-40 | landing | GO #7 GO-HEAD {reviewed} demo:R |\n");
    fs::write(&log, format!("{DECISIONS}{go}")).unwrap();
    git(&decisions, &["commit", "-qam", "go row"]);
    git(&decisions, &["push", "-q", "origin", "main"]);

    let text = |value: &str| py.text(value).unwrap();
    for (key, kind, reference) in [
        ("demo:M", "decision", json!({"id": "D-30"})),
        ("demo:N", "commit", json!({"sha": keeper.sha})),
        ("demo:R", "commit", json!({"sha": reviewed})),
        ("demo:T", "decision", json!({"id": "D-31"})),
    ] {
        keeper.run(
            "add_evidence_router",
            "router",
            &[&text(key), &text(kind), &py.json(&reference).unwrap()],
        );
    }
    for key in ["demo:M", "demo:N", "demo:R"] {
        keeper.run("submit", "l1", &[&text(key), &py.int(1).unwrap()]);
    }
    let card = json!({"outcome": "claim it", "check_cmd": "true"});
    keeper.run(
        "put_card",
        "router",
        &[&text("demo:S"), &py.json(&card).unwrap()],
    );
    // An answer is signalled only to an item with a recorded workflow.
    keeper
        .store
        .attr("conn")
        .unwrap()
        .method(
            "execute",
            &[&text(
                "INSERT INTO attempts(id,key,n,exit_class,workflow_id) \
                 VALUES(1,'demo:A',1,'ok','w1')",
            )],
        )
        .unwrap();
    Fixtures { branch, requests }
}
