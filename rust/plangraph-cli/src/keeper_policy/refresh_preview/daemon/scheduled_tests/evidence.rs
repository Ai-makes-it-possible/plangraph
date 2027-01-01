//! Refusals of the scheduled pass when the merge evidence or the duty scope does not hold.
use super::fixture::{fixture, git, home, item, keys, land, land_steps, registry, Pass};
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_with;
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path};

/// The reason of every listed row, by key.
fn reasons(report: &Value) -> BTreeMap<String, String> {
    let rows = report["listed"].as_array().unwrap();
    rows.iter()
        .map(|row| {
            let text = |field: &str| row[field].as_str().unwrap().to_owned();
            (text("key"), text("reason"))
        })
        .collect()
}

fn head(repo: &Path, revision: &str) -> String {
    let output = pg_worker_core::git_test_support::command(repo)
        .args(["rev-parse", revision])
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

impl Pass<'_> {
    /// The parameters of every statement that contains `part`.
    fn parameters(&self, part: &str) -> Vec<Vec<Value>> {
        let py = self.harness.py;
        let execute = self.conn.attr("execute").unwrap();
        let calls = execute.attr("call_args_list").unwrap();
        let count = execute.attr("call_count").unwrap();
        (0..count.decode_json::<usize>().unwrap())
            .filter_map(|position| {
                let position = py.int(position as _).unwrap();
                let call = calls.method("__getitem__", &[&position]).unwrap();
                let args = call.attr("args").unwrap();
                let sql = py.decode(&args.tuple_at(0).unwrap()).unwrap();
                sql.contains(part)
                    .then(|| args.tuple_at(1).unwrap().decode_json().unwrap())
            })
            .collect()
    }

    /// The details of the audit rows of one kind.
    fn audited(&self, kind: &str) -> Vec<String> {
        let insert = format!("close_seq, {kind}");
        self.parameters(&insert)
            .into_iter()
            .map(|params| params[0].as_str().unwrap().to_owned())
            .collect()
    }

    /// Run the retry over `rows` as the database would list them; the new row of each update.
    fn retry(&self, rows: &Value) -> Vec<Vec<Value>> {
        let py = self.harness.py;
        let result = self.conn.attr("execute").unwrap();
        let result = result.attr("return_value").unwrap();
        // The tables are installed, then the listing answers.
        let answers = py.json(&json!([["true"], [rows.to_string()]])).unwrap();
        result
            .attr("fetchone")
            .unwrap()
            .set("side_effect", &answers)
            .unwrap();
        let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
        let contextlib = py.module("contextlib").unwrap();
        let reader = contextlib
            .method("nullcontext", &[&self.harness.store])
            .unwrap();
        let server = &self.harness.server;
        let reads = mock.call(&[], &[("return_value", &reader)]).unwrap();
        server.set("read_store", &reads).unwrap();
        let lock = py.module("plangraph.keeper.timing").unwrap();
        let lock = lock.method("KeeperLock", &[]).unwrap();
        server.set("lock", &lock).unwrap();
        let write = contextlib.method("nullcontext", &[]).unwrap();
        let writes = mock.call(&[], &[("return_value", &write)]).unwrap();
        self.harness.store.set("_write", &writes).unwrap();
        py.retry_unresolved_duties(server).unwrap();
        self.parameters("UPDATE keeper_deployment SET")
    }
}

/// A key closes only when the landed diff still holds a change of one of its own commits.
#[test]
fn a_delivery_the_landing_lost_stays_open() {
    let Some(py) = interpreter_with(
        module_path!(),
        "a_delivery_the_landing_lost_stays_open",
        home,
    ) else {
        return;
    };
    let repo = tempfile::tempdir().unwrap();
    fixture(repo.path(), &[]);
    let base = "fn first() {}\nfn second() {}\n";
    land_steps(
        repo.path(),
        1,
        &[(
            &[("src/undone.rs", Some(base)), ("src/kept.rs", Some(base))],
            "base",
        )],
    );
    land_steps(
        repo.path(),
        2,
        &[
            (
                &[("src/gone.rs", Some("fn gone() {}\n"))],
                "add\n\nPlan-Item: plangraph:GONE",
            ),
            (&[("src/gone.rs", None)], "drop it again"),
            (&[("src/other.rs", Some("fn other() {}\n"))], "unrelated"),
        ],
    );
    let added = "fn first() {}\nfn added() {}\nfn second() {}\n";
    let later = "fn first() {}\nfn second() {}\nfn later() {}\n";
    land_steps(
        repo.path(),
        3,
        &[
            (
                &[("src/undone.rs", Some(added))],
                "add\n\nPlan-Item: plangraph:UNDONE",
            ),
            (&[("src/undone.rs", Some(later))], "revert and go on"),
        ],
    );
    let both = "fn first() {}\nfn added() {}\nfn second() {}\nfn later() {}\n";
    land_steps(
        repo.path(),
        4,
        &[
            (
                &[("src/kept.rs", Some(added))],
                "add\n\nPlan-Item: plangraph:KEPT",
            ),
            (&[("src/kept.rs", Some(both))], "go on"),
        ],
    );
    let items = ["GONE", "KEPT", "UNDONE"].map(|name| item(name, "open"));
    let pass = Pass::new(&py, repo.path(), items.to_vec());
    let preview = pass.preview();
    assert_eq!(
        keys(&preview, "would_close"),
        ["plangraph:KEPT"],
        "{preview}"
    );
    let lost = "evidence_unverified: landing_net_diff_without_item_change";
    assert_eq!(
        reasons(&preview),
        BTreeMap::from([
            ("plangraph:GONE".to_owned(), lost.to_owned()),
            ("plangraph:UNDONE".to_owned(), lost.to_owned()),
        ])
    );
}

/// One landing that cannot be read holds the key, whatever another landing delivers.
#[test]
fn an_unreadable_landing_holds_a_key_another_landing_delivers() {
    let Some(py) = interpreter_with(
        module_path!(),
        "an_unreadable_landing_holds_a_key_another_landing_delivers",
        home,
    ) else {
        return;
    };
    let repo = tempfile::tempdir().unwrap();
    fixture(repo.path(), &[("src/first.rs", "Plan-Item: plangraph:TWO")]);
    land(repo.path(), 2, "second/only.rs", "Plan-Item: plangraph:TWO");
    let tree = head(repo.path(), "HEAD:second");
    let object = repo
        .path()
        .join(".git/objects")
        .join(&tree[..2])
        .join(&tree[2..]);
    fs::remove_file(object).unwrap();
    let pass = Pass::new(&py, repo.path(), vec![item("TWO", "open")]);
    let preview = pass.preview();
    assert_eq!(preview["would_close"], json!([]), "{preview}");
    assert_eq!(
        reasons(&preview)["plangraph:TWO"],
        "evidence_unverified: landing_diff_unavailable"
    );
}

/// A named merge that is not on the default branch is never replaced by the branch tip.
#[test]
fn an_unverified_merge_repo_revision_stays_refused() {
    let Some(py) = interpreter_with(
        module_path!(),
        "an_unverified_merge_repo_revision_stays_refused",
        home,
    ) else {
        return;
    };
    let repo = tempfile::tempdir().unwrap();
    fixture(repo.path(), &[("src/old.rs", "Plan-Item: plangraph:NAMED")]);
    git(repo.path(), &["checkout", "-qb", "unmerged"]);
    fs::write(repo.path().join("src/new.rs"), "fn new() {}\n").unwrap();
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["commit", "-qm", "not on main"]);
    git(repo.path(), &["checkout", "-q", "main"]);
    let mut named = item("NAMED", "open");
    let revision = head(repo.path(), "unmerged");
    named["note"] = json!(format!("Merge-Repo: plangraph {revision}"));
    let pass = Pass::new(&py, repo.path(), vec![named]);
    for report in [pass.preview(), pass.apply()] {
        assert_eq!(
            reasons(&report)["plangraph:NAMED"],
            "evidence_unverified: merge_repo_revision_unverified",
            "{report}"
        );
    }
    assert!(pass.landed().is_empty());
}

/// A seated item needs a review of the head that landed, unless the request waives it.
#[test]
fn an_unnamed_pass_asks_a_review_of_a_seated_item() {
    let Some(py) = interpreter_with(
        module_path!(),
        "an_unnamed_pass_asks_a_review_of_a_seated_item",
        home,
    ) else {
        return;
    };
    let repo = tempfile::tempdir().unwrap();
    fixture(repo.path(), &[("src/a.rs", "Plan-Item: plangraph:SEATED")]);
    let mut seated = item("SEATED", "open");
    seated["review_tier"] = json!("standard");
    let pass = Pass::new(&py, repo.path(), vec![seated]);
    let mut session = pass.session();
    let builtins = py.module("types").unwrap();
    let refresh = builtins
        .attr("SimpleNamespace")
        .unwrap()
        .call(&[], &[("_bundle", &py.dict().unwrap())])
        .unwrap();
    session.refresh = refresh;
    let request = serde_json::from_value(json!({"apply":false})).unwrap();
    let pages = super::super::pages(
        &session,
        None,
        &request,
        &mut false,
        None,
        &mut super::super::Next::default(),
    )
    .unwrap();
    assert!(pages.would_close.is_empty(), "{:?}", pages.would_close);
    assert_eq!(pages.listed.len(), 1, "{:?}", pages.listed);
}

/// A registry that cannot be read records a duty, and a later pass classifies it again.
#[test]
fn an_unreadable_registry_leaves_a_duty_a_later_pass_resolves() {
    let Some(py) = interpreter_with(
        module_path!(),
        "an_unreadable_registry_leaves_a_duty_a_later_pass_resolves",
        |child| {
            let root = home(child);
            child.env("PG_LANDING_HOSTS", root.path().join("hosts.json"));
            root
        },
    ) else {
        return;
    };
    let repo = tempfile::tempdir().unwrap();
    fixture(
        repo.path(),
        &[(
            "deploy/systemd/fixture.service",
            "Plan-Item: plangraph:OPEN",
        )],
    );
    let pass = Pass::new(&py, repo.path(), vec![item("OPEN", "open")]);
    let unresolved = json!([{"host":"unresolved", "unit":"unresolved"}]);
    let preview = pass.preview();
    let deployment = &preview["would_close"][0]["deployment"];
    assert_eq!(deployment["duties"], unresolved, "{preview}");
    assert_eq!(deployment["disposition"], "pending");
    assert!(deployment["retry"].is_null(), "{preview}");
    pass.apply();
    assert_eq!(pass.recorded()[0].1, unresolved);
    let stored = pass.audited("'unresolved'");
    assert_eq!(stored.len(), 1, "{:?}", pass.writes());

    registry(Path::new(&std::env::var("PG_LANDING_HOSTS").unwrap()));
    let inputs: Value = serde_json::from_str(&stored[0]).unwrap();
    let rows = json!([{"key":"plangraph:OPEN", "epoch":1, "close_seq":7, "inputs":inputs}]);
    let updated = pass.retry(&rows);
    assert_eq!(updated.len(), 1, "{updated:?}");
    assert_eq!(updated[0][0], "pending");
    let duties: Value = serde_json::from_str(updated[0][1].as_str().unwrap()).unwrap();
    assert_eq!(duties, json!([{"host":"code", "unit":"fixture.service"}]));
}
