//! Shared PostgreSQL fixture running the real Keeper daemon and native HTTP bindings.
use super::hooks::{Hook, Journal, DEADLINE};
use postgres::{Client, NoTls};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict},
};
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
    sync::{mpsc, Arc, Mutex},
    thread,
    time::Duration,
};

const CHILD: &str = "PG_SNAPSHOT_INTEGRATION_CHILD";
const MAX_HTTP_BODY: u64 = 64 * 1024 * 1024;

/// Run a real database case in an isolated interpreter, or print a named skip.
pub(super) fn run(name: &str, test: impl FnOnce(&mut Fixture)) {
    let (_, name) = name.split_once("::").unwrap();
    let Some(dsn) = pg_worker_core::test_postgres::authorized_dsn() else {
        eprintln!("SKIP {name}: PLANGRAPH_TEST_PG_DSN is absent");
        return;
    };
    if std::env::var_os(CHILD).is_none() {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", name, "--nocapture"])
            .env(CHILD, "1")
            .env_remove("PG_SCHEMA");
        let timeout = if (name == "keeper_snapshot_cache::reads::keeper_read_phase_fixture"
            && std::env::var_os("PG_KEEPER_READ_PROFILE").is_some())
            || name
                == "keeper_snapshot_cache::read_origin::keeper_live_reads_with_a_delayed_work_index_fetch"
        {
            Duration::from_secs(900)
        } else {
            Duration::from_secs(90)
        };
        let result = pg_worker_core::test_process::execute(
            &child,
            std::time::Instant::now() + timeout,
            pg_worker_core::test_process::Streams::Capture,
        )
        .unwrap();
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && stdout.contains("test result: ok. 1 passed;"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&result.stderr)
        );
        for line in stdout
            .lines()
            .filter(|line| line.starts_with("KEEPER_READ_"))
        {
            println!("{line}");
        }
        return;
    }
    let mut fixture = Fixture::new(&dsn);
    test(&mut fixture);
}

#[derive(Default)]
pub(super) struct Probes {
    pub captures: Arc<Hook>,
    pub selected: Arc<Hook>,
    pub signs: Arc<Hook>,
    pub heads: Arc<Hook>,
    pub publishes: Arc<Hook>,
    pub writes: Arc<Hook>,
    pub auth: Arc<Hook>,
    pub read_closes: Arc<std::sync::atomic::AtomicUsize>,
}

pub(super) struct Fixture {
    pub root: tempfile::TempDir,
    pub world: Py<PyAny>,
    pub schema: String,
    pub db: Client,
    pub probes: Probes,
    pub journal: Journal,
    config: Py<PyAny>,
    stop: Arc<Mutex<Option<Py<PyAny>>>>,
    daemon: Option<thread::JoinHandle<i32>>,
    server: Option<Py<PyAny>>,
    pub endpoint: String,
}

impl Fixture {
    /// Create a private Keeper schema before installing the daemon callbacks.
    fn new(dsn: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let probes = Probes::default();
        let stop = Arc::new(Mutex::new(None));
        let (world, schema, config) = Python::attach(|py| -> PyResult<_> {
            let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let sys = py.import("sys")?;
            for name in ["src", "tests"] { sys.getattr("path")?.call_method1("insert", (0, base.join(name).to_str().unwrap()))?; }
            super::hooks::install_packages(py)?;
            super::hooks::watch_read_closures(py, Arc::clone(&probes.read_closes))?;
            let options = PyDict::new(py);
            options.set_item("dsn", dsn)?;
            let world = py.import("keeper_util")?.getattr("World")?.call((root.path(),), Some(&options))?;
            let schema: String = world.getattr("conn")?.getattr("schema")?.extract()?;
            assert!(schema.starts_with("k_") && schema.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
            py.import("plangraph.keeper.snapshot_sign")?.call_method1(
                "keygen", (root.path().join("snapshot.key"), root.path().join("snapshot.pub")))?;
            let text = json!({"dsn":dsn,"pg_schema":schema,"port":0,"reap_interval":0.1,"signing_key":"snapshot.key","snapshot_pubkey":"snapshot.pub",
                "decisions_file":root.path().join("decisions.md")}).to_string();
            let config = py.import("json")?.call_method1("loads", (text,))?;
            let clock = world.getattr("clock")?;
            let daemon = py.import("plangraph.keeper.daemon")?;
            let make = daemon.getattr("_make_store")?.unbind();
            let clock = clock.unbind();
            let timed = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
                let py = args.py();
                let store = make.bind(py).call(args, kwargs)?;
                store.setattr("clock", clock.bind(py))?;
                Ok::<_, PyErr>(store.unbind())
            })?;
            daemon.setattr("_make_store", timed)?;
            let signal_slot = Arc::clone(&stop);
            let signal = PyCFunction::new_closure(py, None, None, move |args, _| {
                *signal_slot.lock().unwrap() = Some(args.get_item(0)?.unbind());
                Ok::<_, PyErr>(())
            })?;
            daemon.setattr("_install_signals", signal)?;
            for (hook, module, name) in [
                (&probes.captures,"snapshot_filter","build"), (&probes.selected,"snapshot_filter","_selected"), (&probes.signs,"snapshot_sign","sign"),
                (&probes.heads,"anchor","_head"), (&probes.publishes,"snapshot_sign","sig_path"),
                (&probes.writes,"snapshot_io","_atomic_write"), (&probes.auth,"auth","authenticate"),
            ] {
                let module = py.import(format!("plangraph.keeper.{module}"))?;
                hook.install(module.as_any(), name)?;
            }
            plangraph_cli::keeper_policy::bind_embedded_snapshot_cache(py).map_err(pyo3::exceptions::PyRuntimeError::new_err)?;
            Ok((world.unbind(), schema, config.unbind()))
        }).unwrap_or_else(|error| panic!("initialize Keeper fixture: {error}"));
        let db = Client::connect(dsn, NoTls).expect("connect direct fixture cleanup session");
        Self {
            root,
            world,
            schema,
            db,
            probes,
            journal: Journal::new(),
            config,
            stop,
            daemon: None,
            server: None,
            endpoint: String::new(),
        }
    }

    /// Supply per-case inputs before starting the daemon.
    pub(super) fn configure(&self, key: &str, value: Value) {
        Python::attach(|py| {
            let parsed = py
                .import("json")
                .unwrap()
                .call_method1("loads", (value.to_string(),))
                .unwrap();
            self.config.bind(py).set_item(key, parsed).unwrap();
        });
    }

    /// Load the real fixture config for a second server on the same private schema.
    pub(super) fn config<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        py.import("plangraph.keeper.config")?
            .call_method1("Config", (self.config.bind(py), self.root.path()))
    }

    /// Start daemon.run and retain the real server passed through its ready boundary.
    pub(super) fn start(&mut self, debounce: f64) {
        let (send, ready) = mpsc::channel();
        self.daemon = Some(Python::attach(|py| {
            self.config
                .bind(py)
                .set_item("snapshot_debounce_s", debounce)
                .unwrap();
            let config = self.config(py).unwrap().unbind();
            thread::spawn(move || {
                Python::attach(|py| -> PyResult<i32> {
                    let ready = PyCFunction::new_closure(py, None, None, move |args, _| {
                        send.send(args.get_item(0)?.unbind()).map_err(|_| {
                            pyo3::exceptions::PyRuntimeError::new_err("test listener disappeared")
                        })
                    })?;
                    let options = PyDict::new(py);
                    options.set_item("ready", ready)?;
                    py.import("plangraph.keeper.daemon")?
                        .getattr("run")?
                        .call((config.bind(py),), Some(&options))?
                        .extract()
                })
                .unwrap()
            })
        }));
        let server = ready.recv_timeout(DEADLINE).expect("daemon ready");
        let (_, port): (String, u16) = Python::attach(|py| {
            let server = server.bind(py);
            assert!(
                server.hasattr("_native_snapshot_cache").unwrap(),
                "startup did not run the native writer"
            );
            server.getattr("server_address").unwrap().extract().unwrap()
        });
        self.endpoint = format!("http://127.0.0.1:{port}");
        self.server = Some(server);
    }

    /// Stop through the daemon event and wait for writer and audit cleanup.
    pub(super) fn stop(&mut self) -> Option<i32> {
        let runner = self.daemon.take()?;
        if let Some(stop) = self.stop.lock().unwrap().take() {
            Python::attach(|py| stop.bind(py).call_method0("set").unwrap().unbind());
        }
        let outcome = runner.join().unwrap_or(125);
        self.server = None;
        Some(outcome)
    }

    /// Use the installed server object without retaining its interpreter lock across I/O.
    pub(super) fn server<T>(
        &self,
        call: impl for<'py> FnOnce(&Bound<'py, PyAny>) -> PyResult<T>,
    ) -> T {
        Python::attach(|py| call(self.server.as_ref().unwrap().bind(py))).unwrap()
    }

    /// Seed items on the real writer under its lock without scheduling publication.
    pub(super) fn seed(&self, question: bool) {
        self.mutate(|store, router| {
            let py = store.py();
            let util = py.import("keeper_util")?;
            let options = PyDict::new(py);
            if question {
                options.set_item("kind", "question")?;
                options.set_item("operator", true)?;
                options.set_item(
                    "description",
                    "Why: Check the idle question remains visible.\nHow: Ask which fixture view to keep.\n\nDecision parts:\nRef: decision:D-1\nLive: no",
                )?;
                let choices = json!({
                    "options": [
                        {"id":"keep","label":"Keep","consequence":"The current view stays visible."},
                        {"id":"refresh","label":"Refresh","consequence":"The next committed view replaces it."}
                    ],
                    "default":"keep",
                    "blocks":"demo:GOAL"
                });
                let choices = py.import("json")?.call_method1("loads", (choices.to_string(),))?;
                options.set_item("choices", choices)?;
            }
            let key = if question { "Q-TASK" } else { "TASK" };
            let item = util.getattr("defn")?.call((key,), Some(&options))?;
            create_with_goal(store, router, key, item)
        });
    }

    /// Make a committed store change while the HTTP daemon continues reading.
    pub(super) fn mutate(
        &self,
        work: impl for<'py> FnOnce(&Bound<'py, PyAny>, &Bound<'py, PyAny>) -> PyResult<()>,
    ) {
        self.server(|server| {
            let py = server.py();
            let router = self.world.bind(py).call_method1("p", ("router",))?;
            let lock = server.getattr("lock")?;
            let store = server.getattr("store")?;
            lock.call_method0("acquire")?;
            let result = work(&store, &router);
            lock.call_method0("release")?;
            result
        });
    }

    /// Fetch the test world's current bearer value without logging it.
    pub(super) fn token(&self, name: &str) -> String {
        Python::attach(|py| {
            self.world
                .bind(py)
                .call_method1("tok", (name,))
                .unwrap()
                .extract()
                .unwrap()
        })
    }

    /// Dispatch a real authenticated HTTP GET.
    pub(super) fn get(&self, route: &str, who: &str) -> Reply {
        http(&self.endpoint, route, &self.token(who))
    }

    /// Obtain the existing uncached store's JSON with the fixture clock and principal.
    pub(super) fn uncached(&self, verb: &str, filters: Value) -> Vec<u8> {
        self.server(|server| {
            let py = server.py();
            let principal = self.world.bind(py).call_method1("p", ("reader",))?;
            let json = py.import("json")?;
            let filters = json.call_method1("loads", (filters.to_string(),))?;
            let manager = server.call_method0("read_store")?;
            let store = manager.call_method0("__enter__")?;
            let body = store
                .getattr(verb)?
                .call((principal,), Some(filters.cast::<PyDict>()?));
            let none = py.None();
            manager.call_method1("__exit__", (&none, &none, &none))?;
            let text: String = json.call_method1("dumps", (body?,))?.extract()?;
            Ok(text.into_bytes())
        })
    }

    /// Run the native publication entry point used by daemon startup.
    pub(super) fn publish(&self) -> PyResult<()> {
        publish(self.server.as_ref().unwrap())
    }

    /// Clone the real server for publication on a racing native test thread.
    pub(super) fn server_ref(&self) -> Py<PyAny> {
        self.server(|server| Ok(server.clone().unbind()))
    }

    /// Read the detached pair at the public file boundary.
    pub(super) fn pair(&self) -> (Vec<u8>, Vec<u8>) {
        (
            fs::read(self.root.path().join("plan.snapshot.json")).unwrap(),
            fs::read(self.root.path().join("plan.snapshot.json.sig")).unwrap(),
        )
    }

    /// Verify the exact pair through the existing SSH reader.
    pub(super) fn verify(&self) -> PyResult<()> {
        Python::attach(|py| {
            let config = self.config(py)?;
            py.import("plangraph.keeper.snapshot_serve")?
                .call_method1("envelope", (config,))?;
            Ok(())
        })
    }

    /// Install a fixed-time Unix-socket-independent credential or scenario row.
    pub(super) fn sql(&mut self, command: &str) {
        self.db
            .batch_execute(&format!("SET search_path TO {}; {command}", self.schema))
            .unwrap();
    }
}

/// Create a work item and its covering goal in one validated store batch.
pub(super) fn create_with_goal<'py>(
    store: &Bound<'py, PyAny>,
    router: &Bound<'py, PyAny>,
    key: &str,
    item: Bound<'py, PyAny>,
) -> PyResult<()> {
    let py = store.py();
    let options = PyDict::new(py);
    options.set_item("kind", "goal")?;
    let goal = py
        .import("keeper_util")?
        .getattr("defn")?
        .call(("GOAL", [key]), Some(&options))?;
    store.call_method1("create_items", (router, [item, goal]))?;
    Ok(())
}

impl Drop for Fixture {
    /// Release the dedicated schema using a direct PostgreSQL session.
    fn drop(&mut self) {
        let _ = self.stop();
        Python::attach(|py| self.world.bind(py).call_method0("close").unwrap().unbind());
        if let Err(error) = self
            .db
            .batch_execute(&format!("DROP SCHEMA {} CASCADE", self.schema))
        {
            if std::thread::panicking() {
                eprintln!("snapshot fixture schema cleanup failed: {error}");
            } else {
                panic!("snapshot fixture schema cleanup failed: {error}");
            }
        }
    }
}

/// Flush an exact server using the configured native publisher.
pub(super) fn publish(server: &Py<PyAny>) -> PyResult<()> {
    Python::attach(|py| {
        let server = server.bind(py);
        py.import("plangraph.keeper.api")?
            .call_method1("write_snapshot", (server, server.getattr("system")?))?;
        Ok(())
    })
}

pub(super) struct Reply {
    pub status: u16,
    pub mime: String,
    pub decisions_commit: Option<String>,
    pub decisions_status: Option<String>,
    pub body: Vec<u8>,
}

impl Reply {
    /// Decode a JSON entity returned by the HTTP transport.
    pub(super) fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

/// Keep HTTP clients independent of the Python interpreter and server lock.
pub(super) fn http(url: &str, route: &str, token: &str) -> Reply {
    let mut response = super::hooks::http_agent()
        .get(format!("{url}/v1/{route}"))
        .header("Accept-Encoding", "identity")
        .header("Authorization", format!("Bearer {token}"))
        .call()
        .unwrap();
    Reply {
        status: response.status().as_u16(),
        decisions_commit: response
            .headers()
            .get("Keeper-Decisions-Commit")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned),
        decisions_status: response
            .headers()
            .get("Keeper-Decisions-Status")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned),
        mime: response
            .headers()
            .get("Content-Type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .into(),
        body: response
            .body_mut()
            .with_config()
            .limit(MAX_HTTP_BODY)
            .read_to_vec()
            .unwrap(),
    }
}

/// Write a fixture config or token with Keeper's restricted file permissions.
pub(super) fn private(path: &Path, content: impl AsRef<[u8]>) {
    fs::write(path, content).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}
