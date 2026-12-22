//! The daemon's server on a disposable database, with a recording `git` and a lock audit.
use super::super::super::super::daemon::test_support::git;
use super::super::super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw,
};
pub(super) use super::child::interpreter;
use super::client::{agent, answer};
pub(super) use super::client::{fetches, post};
use super::probes::AUDIT;
use pg_worker_core::run::record_io::atomic_write_private_in_existing_dir;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

/// The decision rows every fixture starts with; the third cell holds the tokens.
pub(super) const DECISIONS: &str = "| ID | Note | Scope |\n|---|---|---|\n\
    | D-9 | batch | Closes: demo:B |\n| D-30 | withdraw | Closes: demo:M |\n\
    | D-31 | batch | Closes: demo:T |\n| D-32 | answer | Closes: demo:K |\n\
    | D-33 | waiver | Waives: demo:L |\n| D-1000 | close | CLOSE demo:F |\n";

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

/// One item as `create_items` takes it.
pub(super) fn item(id: &str) -> Value {
    json!({
        "project": "demo", "id": id, "title": format!("title {id}"), "kind": "lane",
        "track": "T0", "owner": "tester", "estimate_h": 1, "depends_on": [],
        "done_criteria": "criteria", "evidence_kinds": ["any"],
        "note": "no deploy needed: test fixture",
    })
}

pub(super) struct Keeper<'py> {
    pub(super) py: &'py Python,
    pub(super) root: tempfile::TempDir,
    pub(super) shims: PathBuf,
    pub(super) server: Object<'py>,
    pub(super) store: Object<'py>,
    pub(super) principals: BTreeMap<&'static str, Object<'py>>,
    pub(super) url: String,
    pub(super) tokens: BTreeMap<&'static str, String>,
    /// The first commit of the code checkout's `main`.
    pub(super) sha: String,
    under_lock: Object<'py>,
    started: Object<'py>,
    /// Dropped after the server is stopped.
    _schema: Option<Schema<'py>>,
}

static DROP: MethodDef = method(c"test_drop_schema", run_drop);

/// Run the teardown statement and hand what it raised, or nothing, to the joining thread.
unsafe extern "C" fn run_drop(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, data, _| {
        let execute = data.tuple_at(0)?;
        let statement = data.tuple_at(1)?;
        let outcome = data.tuple_at(2)?;
        let none = py.module("builtins")?.attr("None")?;
        let arguments = py.arguments(&[&statement])?;
        let error = match execute.forward_keywords(&arguments, std::ptr::null_mut())? {
            Some(_) => String::new(),
            None => py.exception_summary()?,
        };
        outcome.method("append", &[&py.text(&error)?])?;
        Ok(Some(none))
    })
}

/// The fixture's schema, dropped over a connection of its own: the Keeper's may be lost.
pub(super) struct Schema<'py> {
    py: &'py Python,
    name: String,
}

impl<'py> Schema<'py> {
    pub(super) fn of(py: &'py Python, conn: &Object<'py>) -> Self {
        let name = py.decode(&conn.attr("schema").unwrap()).unwrap();
        Self { py, name }
    }
}

impl Drop for Schema<'_> {
    fn drop(&mut self) {
        let py = self.py;
        let dropped = (|| {
            let dsn = py.text(&std::env::var("PG_DSN").map_err(|_| "no PG_DSN")?)?;
            let yes = py.module("builtins")?.attr("True")?;
            let connect = py.module("psycopg")?.attr("connect")?;
            // Teardown must not hang on a database that is gone or a lock a test left.
            let conn = connect.call(
                &[&dsn],
                &[("autocommit", &yes), ("connect_timeout", &py.int(10)?)],
            )?;
            let drop = py.text(&format!(
                "SET lock_timeout = '10s'; DROP SCHEMA \"{}\" CASCADE",
                self.name
            ))?;
            // A host that went away answers nothing, so the client bounds the wait itself.
            let outcome = py.module("builtins")?.method("list", &[])?;
            let data = py.arguments(&[&conn.attr("execute")?, &drop, &outcome])?;
            let thread = py.module("threading")?.attr("Thread")?.call(
                &[],
                &[
                    ("target", &py.scoped_callable(&DROP, &data)?),
                    ("daemon", &yes),
                ],
            )?;
            thread.method("start", &[])?;
            thread.method("join", &[&py.int(20)?])?;
            let outcome: Vec<String> = outcome.decode_json()?;
            match outcome.first().map(String::as_str) {
                Some("") => {}
                Some(error) => return Err(error.to_owned()),
                None => return Err("the teardown did not answer".into()),
            }
            conn.method("close", &[])?;
            Ok::<_, String>(())
        })();
        if let Err(error) = dropped {
            let message = format!("could not drop the fixture schema: {error}");
            // A second panic would abort and hide the first failure.
            assert!(std::thread::panicking(), "{message}");
            eprintln!("{message}");
        }
    }
}

/// Checkouts and a config file under `dir`; returns the file and the first code commit.
pub(super) fn config(dir: &Path, extra: &Value) -> (PathBuf, String) {
    let log = "router/docs/decisions-log.md";
    let decisions = checkout(dir, "decisions", log, DECISIONS, "decisions");
    let code = checkout(dir, "code", "src/a.rs", "a", "work\n\nPlan-Item: demo:C");
    let sha = git(&code, &["rev-parse", "HEAD"]);
    fs::write(dir.join("batch.txt"), "batch\n").unwrap();
    let config = dir.join("keeper.json");
    let mut document = json!({
        "db": dir.join("keeper.db"), "snapshot": dir.join("snap.json"),
        "dsn": std::env::var("PG_DSN").unwrap(), "bind": "127.0.0.1:0",
        "batch_roots": [dir], "decisions_file": decisions.join(log),
        "repos": {"demo": {"path": code, "ref": "origin/main"}, "decisions": decisions},
    });
    for (name, value) in extra.as_object().into_iter().flatten() {
        document[name] = value.clone();
    }
    // The DSN may carry a password, so the file is private from its creation.
    atomic_write_private_in_existing_dir(&config, document.to_string().as_bytes()).unwrap();
    (config, sha)
}

impl<'py> Keeper<'py> {
    /// Start the server as the daemon does: the recorder first, then the listener.
    pub(super) fn start(py: &'py Python, shims: PathBuf) -> Self {
        Self::configured_recorded(py, shims, &json!({}))
    }

    /// Start a server without the daemon's replacements.
    pub(super) fn unrecorded(py: &'py Python, shims: PathBuf) -> Self {
        Self::configured(py, shims, &json!({}))
    }

    /// Start the server as the daemon does, with `extra` config keys.
    pub(super) fn configured_recorded(py: &'py Python, shims: PathBuf, extra: &Value) -> Self {
        crate::keeper_policy::refresh_preview::daemon::before_listening(py).unwrap();
        Self::configured(py, shims, extra)
    }

    /// Start an unrecorded server with `extra` config keys.
    pub(super) fn configured(py: &'py Python, shims: PathBuf, extra: &Value) -> Self {
        let root = tempfile::tempdir().unwrap();
        let (config, sha) = config(root.path(), extra);
        let module = |name| py.module(name).unwrap();
        let cfg = module("plangraph.keeper.config")
            .method(
                "load_config",
                &[&py.text(config.to_str().unwrap()).unwrap()],
            )
            .unwrap();
        let yes = module("builtins").attr("True").unwrap();
        let conn = module("plangraph.keeper.db")
            .attr("open_db")
            .unwrap()
            .call(&[&cfg.attr("db").unwrap()], &[("create", &yes)])
            .unwrap();
        let schema = Schema::of(py, &conn);
        let store = module("plangraph.keeper.daemon")
            .method("_make_store", &[&conn, &cfg])
            .unwrap();
        let server = module("plangraph.keeper.api")
            .attr("make_server")
            .unwrap()
            .call(
                &[&store, &cfg],
                &[("port", &py.int(0).unwrap()), ("log_timing", &yes)],
            )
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
        let mut keeper = Self::attach(py, root, shims, sha, server);
        keeper._schema = Some(schema);
        keeper
    }

    /// Add principals, the lock audit and the items to a server that is listening.
    pub(super) fn attach(
        py: &'py Python,
        root: tempfile::TempDir,
        shims: PathBuf,
        sha: String,
        server: Object<'py>,
    ) -> Self {
        let module = |name| py.module(name).unwrap();
        let text = |value: &str| py.text(value).unwrap();
        let store = server.attr("store").unwrap();
        let conn = store.attr("conn").unwrap();
        let auth = module("plangraph.keeper.auth");
        let (mut tokens, mut principals) = (BTreeMap::new(), BTreeMap::new());
        for (name, role, projects, family) in [
            ("router", "router", json!([]), "a"),
            ("l1", "l1", json!(["demo"]), "a"),
            ("worker", "worker", json!(["demo"]), "b"),
            ("reviewer", "reviewer", json!(["demo"]), "c"),
            ("system", "system", json!([]), "d"),
            ("spawner", "spawner", json!(["demo"]), "e"),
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
        let (host, port): (String, u16) = server
            .attr("server_address")
            .unwrap()
            .decode_json()
            .unwrap();
        let under_lock = module("builtins").method("list", &[]).unwrap();
        let started = module("builtins").method("list", &[]).unwrap();
        let none = module("builtins").attr("None").unwrap();
        let lock = server.attr("lock").unwrap();
        let watched = py
            .arguments(&[&lock, &under_lock, &started, &conn, &none])
            .unwrap();
        module("sys")
            .method(
                "addaudithook",
                &[&py.scoped_callable(&AUDIT, &watched).unwrap()],
            )
            .unwrap();
        let keeper = Self {
            py,
            shims,
            server,
            store,
            principals,
            url: format!("http://{host}:{port}"),
            tokens,
            sha,
            under_lock,
            started,
            root,
            _schema: None,
        };
        keeper.seed();
        keeper
    }

    /// The items the behaviour tests use; C to F are claimed.
    fn seed(&self) {
        let items: Vec<Value> = ["A", "B", "C", "D", "E", "F", "G", "I", "P", "GOAL"]
            .into_iter()
            .map(|id| {
                let mut item = item(id);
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
        self.run("create_items", "router", &[&self.py.json(&items).unwrap()]);
        for key in ["demo:C", "demo:D", "demo:E", "demo:F"] {
            self.claim("l1", key);
        }
    }

    /// Call a store method directly, outside any request.
    pub(super) fn run(&self, method: &str, principal: &str, args: &[&Object<'py>]) -> Object<'py> {
        let mut all = vec![&self.principals[principal]];
        all.extend_from_slice(args);
        self.store.method(method, &all).unwrap()
    }

    pub(super) fn claim(&self, principal: &str, key: &str) {
        self.store
            .attr("claim")
            .unwrap()
            .call(
                &[&self.principals[principal], &self.py.text(key).unwrap()],
                &[("force_stale", &self.py.text("fixture").unwrap())],
            )
            .unwrap();
    }

    /// Run the daemon's hook for a server that is listening.
    pub(super) fn ready(&self) {
        let settings = json!({
            "config": self.root.path().join("keeper.json"),
            "cursor_state": self.root.path().join("cursor.json"),
        });
        self.py
            .daemon_ready(&self.py.json(&settings).unwrap())
            .unwrap()
            .call(&[&self.server], &[])
            .unwrap();
    }

    pub(super) fn post(&self, principal: &str, verb: &str, body: &Value) -> (u16, Value) {
        let token = &self.tokens[principal];
        self.py.native(|| post(&self.url, token, verb, body, None))
    }

    pub(super) fn get(&self, principal: &str, path: &str) -> (u16, Value) {
        let token = &self.tokens[principal];
        self.py.native(|| {
            answer(
                agent()
                    .get(format!("{}/v1/{path}", self.url))
                    .header("Authorization", format!("Bearer {token}"))
                    .call()
                    .unwrap(),
            )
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
        self.item_field(key, "state")
    }

    pub(super) fn item_field(&self, key: &str, field: &str) -> Value {
        let item = self
            .store
            .method("_item", &[&self.py.text(key).unwrap()])
            .unwrap();
        item.decode_json::<Value>().unwrap()[field].clone()
    }

    /// Who holds the merge lock of `repository`.
    pub(super) fn lock_owner(&self, repository: &str) -> String {
        let query = self.py.text("SELECT owner FROM merge_locks WHERE repo=?");
        let value = self.py.arguments(&[&self.py.text(repository).unwrap()]);
        let row = self
            .store
            .attr("conn")
            .unwrap()
            .method("execute", &[&query.unwrap(), &value.unwrap()])
            .unwrap()
            .method("fetchone", &[])
            .unwrap();
        let owner = row.method("__getitem__", &[&self.py.text("owner").unwrap()]);
        self.py.decode(&owner.unwrap()).unwrap()
    }

    /// The `git` and `gh` calls since the last look, as `subcommand<TAB>arguments`.
    pub(super) fn calls(&self) -> Vec<String> {
        let path = self.shims.join("calls");
        let text = fs::read_to_string(&path).unwrap_or_default();
        let _ = fs::remove_file(path);
        text.lines().map(str::to_owned).collect()
    }

    fn drain(list: &Object<'_>) -> Vec<String> {
        let seen = list.decode_json().unwrap();
        list.method("clear", &[]).unwrap();
        seen
    }

    pub(super) fn under_lock(&self) -> Vec<String> {
        Self::drain(&self.under_lock)
    }

    /// Processes and connections since the last look, wherever they started.
    pub(super) fn started(&self) -> Vec<String> {
        Self::drain(&self.started)
    }

    /// Forget the lock spans recorded so far.
    pub(super) fn forget_holds(&self) {
        let lock = self.server.attr("lock").unwrap();
        lock.attr("_spans").unwrap().method("clear", &[]).unwrap();
    }

    /// Wait for the request whose reply arrived to let the lock go: it replies while holding it.
    pub(super) fn wait_until_unlocked(&self) {
        let raw = self.server.attr("lock").unwrap().attr("_lock").unwrap();
        raw.method("acquire", &[]).unwrap();
        raw.method("release", &[]).unwrap();
    }

    /// The longest single hold of the request lock by `verb`, in milliseconds.
    pub(super) fn longest_hold_ms(&self, verb: &str) -> u64 {
        self.wait_until_unlocked();
        let lock = self.server.attr("lock").unwrap();
        let spans = self
            .py
            .module("builtins")
            .unwrap()
            .method("list", &[&lock.attr("_spans").unwrap()])
            .unwrap();
        let spans: Vec<(u64, u64, String)> = spans.decode_json().unwrap();
        spans
            .iter()
            .filter(|(_, _, holder)| holder == verb)
            .map(|(start, end, _)| (end - start) / 1_000_000)
            .max()
            .unwrap_or_else(|| panic!("no hold by {verb}: {spans:?}"))
    }
}

impl Drop for Keeper<'_> {
    /// Stop the server and close its writer, also after a failed test.
    fn drop(&mut self) {
        let _ = self.server.method("shutdown", &[]);
        let _ = self.server.method("server_close", &[]);
        let _ = self
            .store
            .attr("conn")
            .and_then(|conn| conn.method("close", &[]));
    }
}

#[test]
fn a_teardown_that_cannot_drop_its_schema_fails() {
    let Some((py, shims)) = interpreter("fixture::a_teardown_that_cannot_drop_its_schema_fails")
    else {
        return;
    };
    // The test database may be shared: the schema that is missing is named for this run.
    let run = shims.file_name().unwrap().to_string_lossy();
    let missing = Schema {
        py: &py,
        name: format!("{run}_missing"),
    };
    let dropped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(missing)));
    let failure = dropped.expect_err("the teardown accepted a missing schema");
    let message = failure.downcast_ref::<String>().expect("a message");
    assert!(message.contains("InvalidSchemaName"), "{message}");
}
