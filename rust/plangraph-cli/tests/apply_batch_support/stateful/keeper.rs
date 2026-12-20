use super::super::{apply_batch_support::fixed_checkout, keeper_postgres, test_python};
use pg_worker_core::test_process;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{Duration, Instant},
};

pub(super) struct Keeper<'py> {
    pub(super) world: &'py Bound<'py, PyAny>,
    server: Bound<'py, PyAny>,
    thread: Bound<'py, PyAny>,
    pub(super) root: PathBuf,
    checkout: PathBuf,
    url: String,
}

impl Keeper<'_> {
    /// Send a batch through the real script using the fixture's token and checkout.
    pub(super) fn run(&self, batch: &Path, args: &[&str]) -> Output {
        let mut command = test_python::command();
        assert!(test_python::use_cargo_binary(&mut command, "plangraph"));
        command
            .arg(self.checkout.join("tools/apply_batch.py"))
            .arg(batch)
            .args(["--url", &self.url, "--token-file"])
            .arg(self.root.join("token"))
            .args(args);
        self.world.py().detach(|| {
            test_process::execute(
                &command,
                Instant::now() + Duration::from_secs(40),
                test_process::Streams::Capture,
            )
            .unwrap()
        })
    }

    /// Write an ordered batch with a pinned source in the server's allowed root.
    pub(super) fn batch(&self, ops: Vec<Value>) -> PathBuf {
        let note = b"recorded fixture batch\n";
        fs::write(self.root.join("source.txt"), note).unwrap();
        let doc = json!({
            "batch": "fixture", "principal": "router", "source": "source.txt",
            "source_sha256": format!("{:x}", Sha256::digest(note)), "ops": ops,
        });
        let path = self.root.join("batch.yaml");
        fs::write(&path, doc.to_string()).unwrap();
        path
    }

    /// Read one value from the actual Keeper database after the script exits.
    pub(super) fn scalar<T: for<'a> FromPyObject<'a, 'a>>(&self, sql: &str) -> T {
        self.world
            .getattr("conn")
            .unwrap()
            .call_method1("execute", (sql,))
            .unwrap()
            .call_method0("fetchone")
            .unwrap()
            .get_item(0)
            .unwrap()
            .extract()
            .map_err(Into::<PyErr>::into)
            .unwrap()
    }

    /// Seed items through Keeper with the fixture router principal.
    pub(super) fn create(&self, items: Value) {
        let py = self.world.py();
        let items = py
            .import("json")
            .unwrap()
            .call_method1("loads", (items.to_string(),))
            .unwrap();
        self.world
            .getattr("store")
            .unwrap()
            .call_method1(
                "create_items",
                (self.world.call_method1("p", ("router",)).unwrap(), items),
            )
            .unwrap();
    }
}

impl Drop for Keeper<'_> {
    /// Stop the HTTP thread before closing its store and dropping the temporary cluster.
    fn drop(&mut self) {
        let _ = self.server.call_method0("shutdown");
        let _ = self.server.call_method0("server_close");
        let _ = self.thread.call_method1("join", (5,));
    }
}

/// Use the same data as the ordinary or audit-meta Keeper fixture.
pub(super) enum Seed {
    Empty,
    Audit,
}

/// Run the exact test in a child with the shared fixture's clean database environment.
pub(super) fn with_keeper(name: &str, seed: Seed, test: impl FnOnce(&Keeper<'_>)) {
    const CHILD_CASE: &str = "PLANGRAPH_TEST_BATCH_KEEPER_CASE";
    let name = format!("stateful::{name}");
    if env::var(CHILD_CASE).as_deref() != Ok(name.as_str()) {
        let Some(fixture) = keeper_postgres::command() else {
            return;
        };
        let mut child = Command::new(env::current_exe().unwrap());
        child
            .args(["--exact", &name, "--nocapture"])
            .env(CHILD_CASE, &name);
        for (key, value) in fixture.get_envs() {
            match value {
                Some(value) => child.env(key, value),
                None => child.env_remove(key),
            };
        }
        let output = test_process::execute(
            &child,
            Instant::now() + Duration::from_secs(420),
            test_process::Streams::Capture,
        )
        .unwrap();
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed;"),
            "{output:?}"
        );
        return;
    }
    let dsn = env::var("PG_DSN").expect("shared Keeper fixture database");
    assert!(env::var_os("PG_SCHEMA").is_none());
    let root = tempfile::tempdir().unwrap();
    let checkout = fixed_checkout(root.path());
    let plan = root.path().join("plan");
    fs::create_dir(&plan).unwrap();
    Python::attach(|py| {
        add_source_paths(py);
        let world = make_world(py, &plan, seed);
        let _cleanup = WorldCleanup(&world);
        let token: String = world
            .call_method1("tok", ("router",))
            .unwrap()
            .extract()
            .unwrap();
        fs::write(plan.join("token"), token).unwrap();

        let store = world.getattr("store").unwrap();
        let decisions_path = plan.join("DECISIONS.md");
        fs::write(
            &decisions_path,
            "| ID | Note | Scope |\n|---|---|---|\n| D-9 | batch close | Closes: demo:B |\n",
        )
        .unwrap();
        let decisions = py
            .import("plangraph.keeper.evidence_decisions")
            .unwrap()
            .getattr("DecisionsAdapter")
            .unwrap()
            .call1((decisions_path.to_str().unwrap(),))
            .unwrap();
        let context_fields = PyDict::new(py);
        context_fields.set_item("decisions", decisions).unwrap();
        let context = py
            .import("types")
            .unwrap()
            .getattr("SimpleNamespace")
            .unwrap()
            .call((), Some(&context_fields))
            .unwrap();
        store.setattr("ctx", context).unwrap();

        let config = plan.join("keeper.json");
        let doc = json!({
            "db": plan.join("keeper.db"), "snapshot": plan.join("snap.json"),
            "dsn": dsn, "bind": "127.0.0.1:0", "batch_roots": [&plan]
        });
        fs::write(&config, doc.to_string()).unwrap();
        fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
        let config = py
            .import("plangraph.keeper.config")
            .unwrap()
            .call_method1("load_config", (config.to_str().unwrap(),))
            .unwrap();
        let params = PyDict::new(py);
        params.set_item("port", 0).unwrap();
        let server = py
            .import("plangraph.keeper.api")
            .unwrap()
            .getattr("make_server")
            .unwrap()
            .call((store, config), Some(&params))
            .unwrap();
        let address: (String, u16) = server.getattr("server_address").unwrap().extract().unwrap();
        let params = PyDict::new(py);
        params
            .set_item("target", server.getattr("serve_forever").unwrap())
            .unwrap();
        params.set_item("daemon", true).unwrap();
        let thread = py
            .import("threading")
            .unwrap()
            .getattr("Thread")
            .unwrap()
            .call((), Some(&params))
            .unwrap();
        thread.call_method0("start").unwrap();
        test(&Keeper {
            world: &world,
            server,
            thread,
            root: plan,
            checkout,
            url: format!("http://{}:{}", address.0, address.1),
        });
    });
}

/// Import only from stable source paths in the embedded interpreter.
fn add_source_paths(py: Python<'_>) -> PathBuf {
    let source = test_python::cargo_manifest::manifest_dir()
        .join("../..")
        .canonicalize()
        .unwrap();
    let path = py.import("sys").unwrap().getattr("path").unwrap();
    let path = path.cast::<PyList>().unwrap();
    for directory in ["tests", "tools", "src"] {
        path.insert(0, source.join(directory).to_str().unwrap())
            .unwrap();
    }
    source
}

/// Build an empty world or reuse the full audit fixture, which yields its seeded world.
fn make_world<'py>(py: Python<'py>, plan: &Path, seed: Seed) -> Bound<'py, PyAny> {
    match seed {
        Seed::Empty => py
            .import("keeper_util")
            .unwrap()
            .getattr("World")
            .unwrap()
            .call1((plan.to_str().unwrap(),))
            .unwrap(),
        Seed::Audit => py
            .import("test_keeper_audit_meta")
            .unwrap()
            .getattr("w")
            .unwrap()
            .getattr("__wrapped__")
            .unwrap()
            .call1((plan.to_str().unwrap(),))
            .unwrap()
            .call_method0("__next__")
            .unwrap(),
    }
}

struct WorldCleanup<'a, 'py>(&'a Bound<'py, PyAny>);

impl Drop for WorldCleanup<'_, '_> {
    /// Delete the isolated schema after the server has stopped, including after a failed test.
    fn drop(&mut self) {
        let result = (|| -> PyResult<()> {
            let conn = self.0.getattr("conn")?;
            let schema: String = conn.getattr("schema")?.extract()?;
            conn.getattr("_raw")?
                .call_method1("execute", (format!("DROP SCHEMA \"{schema}\" CASCADE"),))?;
            Ok(())
        })();
        let _ = self.0.call_method0("close");
        if let Err(error) = result {
            eprintln!("could not clean up the batch test schema: {error}");
        }
    }
}

/// A lazy Keeper import resolves from source after a temporary Git checkout is removed.
#[test]
fn keeper_imports_survive_a_checkout_being_removed() {
    let fixture = tempfile::tempdir().unwrap();
    let checkout = fixed_checkout(fixture.path());
    Python::attach(|py| {
        let source = add_source_paths(py);
        let package: PathBuf = py
            .import("plangraph.keeper")
            .unwrap()
            .getattr("__file__")
            .unwrap()
            .extract()
            .unwrap();
        assert!(package.starts_with(source.join("src")));
        drop(fixture);
        assert!(!checkout.exists());
        let module: PathBuf = py
            .import("plangraph.keeper.cli")
            .unwrap()
            .getattr("__file__")
            .unwrap()
            .extract()
            .unwrap();
        assert!(module.starts_with(source.join("src")));
    });
}
