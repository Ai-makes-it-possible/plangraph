//! A real repository and the real Store for the tests of the scheduled close pass.
use super::{daemon_pages, Object, Python, Session};
use crate::keeper_policy::refresh_preview::scope::tests::delivery::harness::Harness;
use serde_json::{json, Value};
use std::{fs, path::Path};

const UNIT: &str = "fixture.service";

/// Run fixture Git in an isolated identity.
pub(super) fn git(repo: &Path, args: &[&str]) {
    let output = pg_worker_core::git_test_support::command(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
}

/// One branch commit: the files it writes or removes, and its message.
pub(super) type Step<'a> = (&'a [(&'a str, Option<&'a str>)], &'a str);

/// Merge one pull request that adds `file` under the given trailer block.
pub(super) fn land(repo: &Path, number: u32, file: &str, trailers: &str) {
    let message = format!("deliver\n\n{trailers}");
    land_steps(repo, number, &[(&[(file, Some("delivery\n"))], &message)]);
}

/// Merge one pull request made of the given branch commits.
pub(super) fn land_steps(repo: &Path, number: u32, steps: &[Step<'_>]) {
    let branch = format!("delivery-{number}");
    git(repo, &["checkout", "-qb", &branch]);
    for (files, message) in steps {
        for (file, content) in *files {
            let path = repo.join(file);
            match content {
                Some(content) => {
                    fs::create_dir_all(path.parent().unwrap()).unwrap();
                    fs::write(path, content).unwrap();
                }
                None => fs::remove_file(path).unwrap(),
            }
        }
        git(repo, &["add", "-A"]);
        git(repo, &["commit", "-qm", message]);
    }
    git(repo, &["checkout", "-q", "main"]);
    let message = format!("Merge pull request #{number} from fixture/{branch}");
    git(repo, &["merge", "--no-ff", "-qm", &message, &branch]);
}

/// A repository with one deployable unit and one delivery per fixture item.
pub(super) fn fixture(repo: &Path, deliveries: &[(&str, &str)]) {
    git(repo, &["init", "-qb", "main"]);
    fs::create_dir(repo.join("deploy")).unwrap();
    let manifest = format!(
        "[[unit]]\nname = \"fixture\"\nfiles = [\"{UNIT}\"]\nenable = \"{UNIT}\"\n\
         hosts = [\"keeper\"]\nfirst_run = \"start it\"\n"
    );
    fs::write(repo.join("deploy/manifest.toml"), manifest).unwrap();
    git(repo, &["add", "."]);
    git(repo, &["commit", "-qm", "base"]);
    for (number, (file, trailers)) in deliveries.iter().enumerate() {
        land(repo, number as u32 + 1, file, trailers);
    }
}

/// Enrol one host with the keeper role for this project.
pub(super) fn registry(path: &Path) {
    let example = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/schemas/examples/hosts.example.json");
    let mut data: Value = serde_json::from_slice(&fs::read(example).unwrap()).unwrap();
    data["hosts"][0]["env"]["PG_HOST_ROLES"] = json!("keeper");
    data["hosts"][1]["repos"]
        .as_object_mut()
        .unwrap()
        .remove("plangraph");
    fs::write(path, data.to_string()).unwrap();
}

/// Give the child a home of its own, so the host's marker never decides a test.
pub(super) fn home(child: &mut std::process::Command) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    child.env("HOME", root.path());
    root
}

pub(super) fn item(name: &str, state: &str) -> Value {
    json!({
        "key":format!("plangraph:{name}"), "project":"plangraph", "state":state, "epoch":1,
        "kind":"lane", "review_tier":"none", "note":"", "depends_on":[], "sensitive":false
    })
}

/// The real Store over the fixture, with a unit that never reports healthy.
pub(super) struct Pass<'py> {
    pub(super) harness: Harness<'py>,
    pub(super) items: Vec<Value>,
    pub(super) stored: Object<'py>,
    pub(super) conn: Object<'py>,
    pub(super) land: Object<'py>,
}

impl<'py> Pass<'py> {
    pub(super) fn new(py: &'py Python, repo: &Path, items: Vec<Value>) -> Self {
        let repos = json!({"plangraph":{"path":repo, "allow_plain_merge_landing":true}});
        Self::over(py, repo, &repos, items)
    }

    /// The same Store over several registered repositories.
    pub(super) fn over(py: &'py Python, repo: &Path, repos: &Value, items: Vec<Value>) -> Self {
        // The daemon installs these at start, ahead of the gates of its ready callback.
        py.bind_deployment().unwrap();
        let harness = Harness::new(py, repo, repos, false);
        let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
        let stub = |value: &Object<'py>| mock.call(&[], &[("return_value", value)]).unwrap();
        let store = &harness.store;
        let conn = store.attr("conn").unwrap();
        conn.set(
            "lost",
            &py.module("builtins").unwrap().attr("False").unwrap(),
        )
        .unwrap();
        conn.attr("execute")
            .unwrap()
            .attr("return_value")
            .unwrap()
            .attr("fetchone")
            .unwrap()
            .set("return_value", &py.json(&json!(["true"])).unwrap())
            .unwrap();
        let sensitive = py
            .module("operator")
            .unwrap()
            .method("itemgetter", &[&py.text("sensitive").unwrap()])
            .unwrap();
        store
            .set("_card_requires_non_anthropic_seats", &sensitive)
            .unwrap();
        for (name, value) in [
            ("_live_status", py.text("live_evidence_missing").unwrap()),
            ("_deploy_pending", py.json(&json!([UNIT])).unwrap()),
            ("_note_merged_parts", py.json(&Value::Null).unwrap()),
        ] {
            store.set(name, &stub(&value)).unwrap();
        }
        let rows = items
            .iter()
            .map(|row| (row["key"].as_str().unwrap(), row))
            .collect::<std::collections::BTreeMap<_, _>>();
        let stored = py.json(&rows).unwrap();
        store.set("_item", &stored.attr("get").unwrap()).unwrap();
        let land = stub(&py.json(&json!({"state":"done"})).unwrap());
        store.set("_land_merged", &land).unwrap();
        let lock = py
            .module("threading")
            .unwrap()
            .method("RLock", &[])
            .unwrap();
        harness.server.set("lock", &lock).unwrap();
        Self {
            harness,
            items,
            stored,
            conn,
            land,
        }
    }

    /// Keep a row readable that is no longer a close candidate.
    pub(super) fn define(&self, row: &Value) {
        let py = self.harness.py;
        let key = py.text(row["key"].as_str().unwrap()).unwrap();
        self.stored
            .method("__setitem__", &[&key, &py.json(row).unwrap()])
            .unwrap();
    }

    /// Warm the index again and hand out a fresh committed reader of the Store.
    pub(super) fn session(&self) -> Session<'py> {
        let py = self.harness.py;
        self.harness.warm(&self.items);
        let view = py
            .module("copy")
            .unwrap()
            .method("copy", &[&self.harness.store])
            .unwrap();
        let reader = py
            .module("contextlib")
            .unwrap()
            .method("nullcontext", &[&view])
            .unwrap();
        let open = py
            .module("unittest.mock")
            .unwrap()
            .attr("Mock")
            .unwrap()
            .call(&[], &[("return_value", &reader)])
            .unwrap();
        self.harness.server.set("read_store", &open).unwrap();
        let builtins = py.module("builtins").unwrap();
        Session {
            py,
            server: self.harness.server.owned(),
            refresh: py.dict().unwrap(),
            none: builtins.attr("None").unwrap(),
            no: builtins.attr("False").unwrap(),
        }
    }

    pub(super) fn preview(&self) -> Value {
        let py = self.harness.py;
        self.preview_page(&py.dict().unwrap(), None)
    }

    /// One preview page; the pages of one pass share `bundle`.
    pub(super) fn preview_page(&self, bundle: &Object<'py>, after: Option<&str>) -> Value {
        let session = self.session();
        let py = session.py;
        let yes = py.module("builtins").unwrap().attr("True").unwrap();
        let after = after.map(|key| py.text(key).unwrap());
        session
            .preview_page(
                &self.harness.principal,
                &session.none,
                bundle,
                &py.int(100).unwrap(),
                after.as_ref().unwrap_or(&session.none),
                &yes,
                None,
                &session.none,
            )
            .unwrap()
            .decode_json()
            .unwrap()
    }

    pub(super) fn apply(&self) -> Value {
        let py = self.harness.py;
        self.apply_page(&py.dict().unwrap(), None)
    }

    /// One applying page; the pages of one pass share `bundle`.
    pub(super) fn apply_page(&self, bundle: &Object<'py>, after: Option<&str>) -> Value {
        let session = self.session();
        let after = after.map(|key| session.py.text(key).unwrap());
        daemon_pages::apply_committed(
            &session,
            None,
            &self.harness.principal,
            bundle,
            after.as_ref().unwrap_or(&session.none),
            &session.none,
        )
        .unwrap()
        .decode_json()
        .unwrap()
    }

    /// The statements that changed the database so far.
    pub(super) fn writes(&self) -> Vec<String> {
        let py = self.harness.py;
        let execute = self.conn.attr("execute").unwrap();
        let calls = execute.attr("call_args_list").unwrap();
        let count = execute.attr("call_count").unwrap();
        (0..count.decode_json::<usize>().unwrap())
            .map(|position| {
                let position = py.int(position as _).unwrap();
                let call = calls.method("__getitem__", &[&position]).unwrap();
                let args = call.attr("args").unwrap();
                py.decode(&args.tuple_at(0).unwrap()).unwrap()
            })
            .filter(|sql| {
                ["INSERT", "UPDATE", "DELETE"]
                    .iter()
                    .any(|verb| sql.trim_start().starts_with(verb))
            })
            .collect()
    }

    /// The deployment rows the apply wrote: `(key, duties)`.
    pub(super) fn recorded(&self) -> Vec<(String, Value)> {
        let py = self.harness.py;
        let execute = self.conn.attr("execute").unwrap();
        let calls = execute.attr("call_args_list").unwrap();
        let count = execute
            .attr("call_count")
            .unwrap()
            .decode_json::<usize>()
            .unwrap();
        (0..count)
            .filter_map(|position| {
                let args = calls
                    .method("__getitem__", &[&py.int(position as _).unwrap()])
                    .unwrap()
                    .attr("args")
                    .unwrap();
                let sql = py.decode(&args.tuple_at(0).unwrap()).unwrap();
                if !sql.contains("INSERT INTO keeper_deployment (") {
                    return None;
                }
                let params: Vec<Value> = args.tuple_at(1).unwrap().decode_json().unwrap();
                let duties = serde_json::from_str(params[3].as_str().unwrap()).unwrap();
                Some((params[5].as_str().unwrap().to_owned(), duties))
            })
            .collect()
    }

    /// Add the pinned index of another registered repository to the warmed ones.
    pub(super) fn warm_also(&self, project: &str) {
        let py = self.harness.py;
        let store = &self.harness.store;
        let project = py.text(project).unwrap();
        let git = store
            .method("_adapter", &[&py.text("git").unwrap()])
            .unwrap();
        let index = py
            .module("plangraph.keeper.context_sources")
            .unwrap()
            .method("work_index", &[&git, &project])
            .unwrap();
        let warmed = store.attr("_warmed").unwrap();
        warmed.method("__setitem__", &[&project, &index]).unwrap();
        let active = self
            .items
            .iter()
            .map(|item| [&item["key"], &item["project"]])
            .collect::<Vec<_>>();
        crate::keeper_policy::refresh_preview::observations::warm(
            py,
            store,
            &git,
            &project,
            &index,
            &py.json(&active).unwrap(),
            &py.dict().unwrap(),
        )
        .unwrap();
    }

    /// `(key, keyword arguments)` of every close the Store performed.
    pub(super) fn landed(&self) -> Vec<(String, Value)> {
        let py = self.harness.py;
        let calls = self.land.attr("call_args_list").unwrap();
        let count = self
            .land
            .attr("call_count")
            .unwrap()
            .decode_json::<usize>()
            .unwrap();
        (0..count)
            .map(|position| {
                let call = calls
                    .method("__getitem__", &[&py.int(position as _).unwrap()])
                    .unwrap();
                let fresh = call.attr("args").unwrap().tuple_at(1).unwrap();
                let key = fresh
                    .method("__getitem__", &[&py.text("key").unwrap()])
                    .unwrap();
                let kwargs = call.attr("kwargs").unwrap();
                let release = kwargs
                    .method("__getitem__", &[&py.text("release").unwrap()])
                    .unwrap();
                (
                    py.decode(&key).unwrap(),
                    json!({"release":release.decode_json::<bool>().unwrap()}),
                )
            })
            .collect()
    }
}

pub(super) fn keys(report: &Value, field: &str) -> Vec<String> {
    report[field]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["key"].as_str().unwrap().to_owned())
        .collect()
}
