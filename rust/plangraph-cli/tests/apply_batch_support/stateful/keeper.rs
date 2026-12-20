use super::super::{apply_batch_support::fixed_checkout, test_python};
use pg_worker_core::{test_postgres, test_process};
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
    pub(super) world: Bound<'py, PyAny>,
    server: Bound<'py, PyAny>,
    thread: Bound<'py, PyAny>,
    pub(super) root: PathBuf,
    checkout: PathBuf,
    url: String,
    cleanup_schema: Option<String>,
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
        if let Some(schema) = &self.cleanup_schema {
            let cleanup = self.world.getattr("conn").and_then(|conn| {
                conn.getattr("_raw")?
                    .call_method1("execute", (format!("DROP SCHEMA \"{schema}\" CASCADE"),))
            });
            if let Err(error) = cleanup {
                eprintln!("could not clean up the batch test schema: {error}");
            }
        }
        let _ = self.world.call_method0("close");
    }
}

/// Use the shared Keeper world against a private cluster or the authorized test database.
pub(super) fn with_keeper(test: impl FnOnce(&Keeper<'_>)) {
    let dsn = test_postgres::authorized_dsn();
    let shared_database = dsn.is_some();
    assert!(
        !shared_database || env::var_os("PG_SCHEMA").is_none_or(|schema| schema.is_empty()),
        "the batch test must derive its own schema on a shared test database"
    );
    let tools = test_postgres::tools(&env::var_os("PATH").unwrap_or_default());
    let fixture = if dsn.is_none() {
        let tools = tools.expect("PostgreSQL tools or PLANGRAPH_TEST_PG_DSN are required");
        Some(
            test_postgres::Fixture::start(
                &tools,
                Instant::now() + Duration::from_secs(120),
                |path| Command::new(path),
            )
            .unwrap(),
        )
    } else {
        None
    };
    let dsn = dsn
        .as_deref()
        .or_else(|| fixture.as_ref().map(test_postgres::Fixture::dsn))
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let checkout = fixed_checkout(root.path());
    let plan = root.path().join("plan");
    fs::create_dir(&plan).unwrap();
    Python::attach(|py| {
        let source = test_python::cargo_manifest::manifest_dir().join("../..");
        let path = py.import("sys").unwrap().getattr("path").unwrap();
        let path = path.cast::<PyList>().unwrap();
        for directory in [
            source.join("tests"),
            checkout.join("tools"),
            checkout.join("src"),
        ] {
            path.insert(0, directory.to_str().unwrap()).unwrap();
        }

        let params = PyDict::new(py);
        params.set_item("backend", "postgres").unwrap();
        params.set_item("dsn", dsn).unwrap();
        let world = py
            .import("keeper_util")
            .unwrap()
            .getattr("World")
            .unwrap()
            .call((plan.to_str().unwrap(),), Some(&params))
            .unwrap();
        let cleanup_schema = shared_database.then(|| {
            let schema: String = py
                .import("plangraph.keeper.db_pg")
                .unwrap()
                .call_method1("derive_schema", (plan.join("keeper.db").to_str().unwrap(),))
                .unwrap()
                .extract()
                .unwrap();
            assert!(world
                .getattr("conn")
                .unwrap()
                .getattr("schema")
                .unwrap()
                .eq(&schema)
                .unwrap());
            schema
        });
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
            world,
            server,
            thread,
            root: plan,
            checkout,
            url: format!("http://{}:{}", address.0, address.1),
            cleanup_schema,
        });
    });
}
