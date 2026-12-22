//! The daemon's server on a disposable database, with a recording `git` and a lock audit.
use super::super::super::super::daemon::test_support::{interpreter_with, keeper_postgres};
use super::super::super::{Object, Python};
use super::probes::{fake_git, AUDIT, FAKE_GH};
use pg_worker_core::{executable_test_support::write_executable, git_test_support};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

/// Run a test in its own interpreter with a disposable database and the recording `git`.
pub(super) fn interpreter(name: &str) -> Option<(Python, PathBuf)> {
    const SHIMS: &str = "PG_UNLOCKED_SHIMS";
    // The test names are relative to the parent `tests` module.
    let tests = module_path!().trim_end_matches("::fixture");
    let py = interpreter_with(tests, name, |child| {
        child.env_remove(SHIMS);
        let shims = tempfile::tempdir().unwrap();
        let postgres = keeper_postgres::command();
        if let Some(postgres) = &postgres {
            for (key, value) in postgres.get_envs() {
                match value {
                    Some(value) => child.env(key, value),
                    None => child.env_remove(key),
                };
            }
            let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
                .map(|directory| directory.join("git"))
                .find(|path| path.is_file())
                .expect("git on PATH");
            write_executable(shims.path().join("git"), fake_git(&real));
            write_executable(shims.path().join("gh"), FAKE_GH);
            let path = std::env::join_paths(
                std::iter::once(shims.path().to_owned())
                    .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
            )
            .unwrap();
            child.env("PATH", path).env(SHIMS, shims.path());
        }
        (postgres, shims)
    })?;
    std::env::var_os(SHIMS).map(|shims| (py, shims.into()))
}

pub(super) fn git(repo: &Path, args: &[&str]) -> String {
    let output = git_test_support::command(repo).args(args).output().unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// A checkout with a pushed `main` on a local bare origin, holding one file.
fn checkout(root: &Path, name: &str, file: &str, text: &str, message: &str) -> PathBuf {
    let origin = root.join(format!("{name}.git"));
    let clone = root.join(name);
    fs::create_dir(&origin).unwrap();
    git(&origin, &["init", "-q", "--bare", "-b", "main"]);
    fs::create_dir(&clone).unwrap();
    git(&clone, &["init", "-q", "-b", "main"]);
    git(
        &clone,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    let path = clone.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
    git(&clone, &["add", "-A"]);
    git(&clone, &["commit", "-qm", message]);
    git(&clone, &["push", "-q", "origin", "main"]);
    git(&clone, &["fetch", "-q", "origin"]);
    clone
}

pub(super) struct Keeper<'py> {
    py: &'py Python,
    pub(super) root: tempfile::TempDir,
    shims: PathBuf,
    pub(super) server: Object<'py>,
    pub(super) store: Object<'py>,
    ready: Object<'py>,
    under_lock: Object<'py>,
    lines: Object<'py>,
    pub(super) url: String,
    pub(super) tokens: BTreeMap<&'static str, String>,
    pub(super) sha: String,
}

impl<'py> Keeper<'py> {
    /// Start the server the daemon builds; [`Self::install`] adds the daemon's replacements.
    pub(super) fn start(py: &'py Python, shims: PathBuf) -> Self {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let decisions = checkout(
            dir,
            "decisions",
            "router/docs/decisions-log.md",
            "| ID | Note | Scope |\n|---|---|---|\n| D-9 | batch close | Closes: demo:B |\n\
             | D-1000 | close | CLOSE demo:F |\n",
            "decisions",
        );
        let code = checkout(dir, "code", "src/a.rs", "a", "work\n\nPlan-Item: demo:C");
        let sha = git(&code, &["rev-parse", "HEAD"]);
        fs::write(dir.join("batch.txt"), "batch\n").unwrap();
        let config = dir.join("keeper.json");
        let document = json!({
            "db": dir.join("keeper.db"), "snapshot": dir.join("snap.json"),
            "dsn": std::env::var("PG_DSN").unwrap(), "bind": "127.0.0.1:0",
            "batch_roots": [dir],
            "decisions_file": decisions.join("router/docs/decisions-log.md"),
            "repos": {"demo": code, "decisions": decisions},
        });
        fs::write(&config, document.to_string()).unwrap();
        fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();

        let module = |name| py.module(name).unwrap();
        let text = |value: &str| py.text(value).unwrap();
        let cfg = module("plangraph.keeper.config")
            .method("load_config", &[&text(config.to_str().unwrap())])
            .unwrap();
        let yes = module("builtins").attr("True").unwrap();
        let conn = module("plangraph.keeper.db")
            .attr("open_db")
            .unwrap()
            .call(&[&cfg.attr("db").unwrap()], &[("create", &yes)])
            .unwrap();
        let store = module("plangraph.keeper.daemon")
            .method("_make_store", &[&conn, &cfg])
            .unwrap();
        let auth = module("plangraph.keeper.auth");
        let mut tokens = BTreeMap::new();
        let mut principals = BTreeMap::new();
        for (name, role, projects, family) in [
            ("router", "router", json!([]), "a"),
            ("l1", "l1", json!(["demo"]), "a"),
            ("worker", "worker", json!(["demo"]), "b"),
            ("reviewer", "reviewer", json!(["demo"]), "c"),
            ("system", "system", json!([]), "d"),
        ] {
            let token = auth
                .attr("add_principal")
                .unwrap()
                .call(
                    &[
                        &conn,
                        &text(name),
                        &text(role),
                        &py.json(&projects).unwrap(),
                    ],
                    &[("family", &text(family))],
                )
                .unwrap();
            principals.insert(name, auth.method("authenticate", &[&conn, &token]).unwrap());
            tokens.insert(name, py.decode(&token).unwrap());
        }
        let items: Vec<Value> = ["A", "B", "C", "D", "E", "F", "G", "I", "P", "GOAL"]
            .into_iter()
            .map(|id| {
                let mut item = json!({
                    "project": "demo", "id": id, "title": format!("title {id}"), "kind": "lane",
                    "track": "T0", "owner": "tester", "estimate_h": 1, "depends_on": [],
                    "done_criteria": "criteria", "evidence_kinds": ["any"],
                    "note": "no deploy needed: test fixture",
                });
                if matches!(id, "B" | "F") {
                    item["review_tier"] = json!("none");
                    item["evidence_kinds"] = json!(["decision"]);
                }
                if id == "P" {
                    item["kind"] = json!("gate");
                    item["depends_on"] = json!(["demo:I"]);
                }
                if id == "GOAL" {
                    item["kind"] = json!("goal");
                    item["depends_on"] = json!(
                        ["A", "B", "C", "D", "E", "F", "G", "P"].map(|id| format!("demo:{id}"))
                    );
                }
                item
            })
            .collect();
        store
            .method(
                "create_items",
                &[&principals["router"], &py.json(&items).unwrap()],
            )
            .unwrap();
        for key in ["demo:C", "demo:D", "demo:E", "demo:F"] {
            store
                .attr("claim")
                .unwrap()
                .call(
                    &[&principals["l1"], &text(key)],
                    &[("force_stale", &text("fixture"))],
                )
                .unwrap();
        }

        let timing = module("plangraph.keeper.timing");
        let lines = module("builtins").method("list", &[]).unwrap();
        timing
            .set("_output", &lines.attr("append").unwrap())
            .unwrap();
        // Every release of the request lock prints its own hold.
        timing.set("_LONG_NS", &py.int(0).unwrap()).unwrap();
        let ready = py
            .daemon_ready(
                &py.json(&json!({"config": config, "cursor_state": dir.join("cursor.json")}))
                    .unwrap(),
            )
            .unwrap();
        let server = module("plangraph.keeper.api")
            .attr("make_server")
            .unwrap()
            .call(
                &[&store, &cfg],
                &[("port", &py.int(0).unwrap()), ("log_timing", &yes)],
            )
            .unwrap();
        let (host, port): (String, u16) = server
            .attr("server_address")
            .unwrap()
            .decode_json()
            .unwrap();
        module("threading")
            .attr("Thread")
            .unwrap()
            .call(
                &[],
                &[
                    ("target", &server.attr("serve_forever").unwrap()),
                    ("daemon", &yes),
                ],
            )
            .unwrap()
            .method("start", &[])
            .unwrap();
        let under_lock = module("builtins").method("list", &[]).unwrap();
        let watched = py
            .arguments(&[&server.attr("lock").unwrap(), &under_lock])
            .unwrap();
        module("sys")
            .method(
                "addaudithook",
                &[&py.scoped_callable(&AUDIT, &watched).unwrap()],
            )
            .unwrap();
        Self {
            py,
            root,
            shims,
            server,
            store,
            ready,
            under_lock,
            lines,
            url: format!("http://{host}:{port}"),
            tokens,
            sha,
        }
    }

    /// Install exactly what the daemon installs once its server is ready.
    pub(super) fn install(&self) {
        self.ready.call(&[&self.server], &[]).unwrap();
    }

    pub(super) fn post(&self, principal: &str, verb: &str, body: &Value) -> (u16, Value) {
        let token = &self.tokens[principal];
        self.py.native(|| post(&self.url, token, verb, body))
    }

    pub(super) fn get(&self, principal: &str, path: &str) -> (u16, Value) {
        let token = &self.tokens[principal];
        self.py.native(|| {
            let response = agent()
                .get(format!("{}/v1/{path}", self.url))
                .header("Authorization", format!("Bearer {token}"))
                .call()
                .unwrap();
            answer(response)
        })
    }

    pub(super) fn batch_ref(&self) -> String {
        let path = self.root.path().join("batch.txt");
        let digest = Sha256::digest(fs::read(&path).unwrap());
        format!("{}@{digest:x}", path.display())
    }

    /// The four operations of a close batch, on `demo:B`.
    pub(super) fn close_batch(&self) -> Value {
        json!({"batch_ref": self.batch_ref(), "ops": [
            {"op": "edit", "key": "demo:B", "fields": {"title": "closing"}},
            {"op": "legacy_state", "key": "demo:B", "state": "claimed", "note": "close"},
            {"op": "add_evidence", "key": "demo:B", "kind": "decision", "ref": {"id": "D-9"}},
            {"op": "close_on_decision", "key": "demo:B"},
        ]})
    }

    pub(super) fn state(&self, key: &str) -> Value {
        let item = self
            .store
            .method("_item", &[&self.py.text(key).unwrap()])
            .unwrap();
        item.decode_json::<Value>().unwrap()["state"].clone()
    }

    /// The `git` and `gh` calls since the last look.
    pub(super) fn calls(&self) -> Vec<String> {
        let path = self.shims.join("calls");
        let text = fs::read_to_string(&path).unwrap_or_default();
        let _ = fs::remove_file(path);
        text.lines().map(str::to_owned).collect()
    }

    pub(super) fn under_lock(&self) -> Vec<String> {
        let seen = self.under_lock.decode_json().unwrap();
        self.under_lock.method("clear", &[]).unwrap();
        seen
    }

    /// The longest single hold of the request lock by `verb`, in milliseconds.
    pub(super) fn longest_hold_ms(&self, verb: &str) -> u64 {
        let lines: Vec<String> = self.lines.decode_json().unwrap();
        let holder = format!("lock_hold holder={verb} hold_ms=");
        lines
            .iter()
            .filter_map(|line| line.split_once(&holder)?.1.parse().ok())
            .max()
            .unwrap_or_else(|| panic!("no hold line for {verb}: {lines:?}"))
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .into()
}

pub(super) fn post(url: &str, token: &str, verb: &str, body: &Value) -> (u16, Value) {
    let response = agent()
        .post(format!("{url}/v1/{verb}"))
        .header("Authorization", format!("Bearer {token}"))
        .send_json(body)
        .unwrap();
    answer(response)
}

fn answer(mut response: ureq::http::Response<ureq::Body>) -> (u16, Value) {
    let text = response.body_mut().read_to_string().unwrap();
    (
        response.status().as_u16(),
        serde_json::from_str(&text).unwrap_or(Value::Null),
    )
}
