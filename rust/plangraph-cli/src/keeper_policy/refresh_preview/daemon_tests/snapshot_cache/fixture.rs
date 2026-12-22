//! Disposable configured PostgreSQL and HTTP fixture for the native snapshot tests.
use super::super::{Object, Python};
use serde_json::json;
use std::time::Duration;

/// Convert a fixture path into an interpreter argument.
pub(super) fn path_text<'py>(py: &'py Python, path: &std::path::Path) -> Object<'py> {
    py.text(path.to_str().unwrap()).unwrap()
}

pub(super) struct Fixture<'py> {
    pub(super) root: tempfile::TempDir,
    py: &'py Python,
    pub(super) world: Object<'py>,
    pub(super) server: Object<'py>,
    thread: Object<'py>,
    api: Object<'py>,
    pub(super) endpoint: String,
}

/// Run a configured Keeper listener against the authorized test database.
impl<'py> Fixture<'py> {
    /// Open a fresh derived schema and start the normal HTTP server.
    pub(super) fn new(py: &'py Python, signed: bool) -> Self {
        let dsn = pg_worker_core::test_postgres::authorized_dsn()
            .expect("snapshot HTTP fixtures require PLANGRAPH_TEST_PG_DSN");
        let root = tempfile::tempdir().unwrap();
        assert!(
            std::env::var_os("PG_SCHEMA").is_none(),
            "use the test's derived schema"
        );
        let util = py.module("keeper_util").unwrap();
        let root_path = path_text(py, root.path());
        let dsn_value = py.text(&dsn).unwrap();
        let world = util
            .attr("World")
            .unwrap()
            .call(&[&root_path], &[("dsn", &dsn_value)])
            .unwrap();
        let mut config = json!({"dsn":dsn,"snapshot_debounce_s":0});
        if signed {
            let sign = py.module("plangraph.keeper.snapshot_sign").unwrap();
            let private = path_text(py, &root.path().join("snapshot.key"));
            let public = path_text(py, &root.path().join("snapshot.pub"));
            sign.method("keygen", &[&private, &public]).unwrap();
            config["signing_key"] = json!("snapshot.key");
            config["snapshot_pubkey"] = json!("snapshot.pub");
        }
        let config_module = py.module("plangraph.keeper.config").unwrap();
        let data = py.json(&config).unwrap();
        let cfg = config_module
            .method("Config", &[&data, &root_path])
            .unwrap();
        let api = py.module("plangraph.keeper.api").unwrap();
        let address = py.json(&("127.0.0.1", 0)).unwrap();
        let store = world.attr("store").unwrap();
        let server = api
            .method("KeeperHTTPServer", &[&address, &store, &cfg])
            .unwrap();
        let address = server.attr("server_address").unwrap();
        let (_, port): (String, u16) = address.decode_json().unwrap();
        let threading = py.module("threading").unwrap();
        let serve = server.attr("serve_forever").unwrap();
        let thread = threading
            .attr("Thread")
            .unwrap()
            .call(&[], &[("target", &serve)])
            .unwrap();
        thread.method("start", &[]).unwrap();
        Self {
            root,
            py,
            world,
            server,
            thread,
            api,
            endpoint: format!("http://127.0.0.1:{port}"),
        }
    }

    /// Forward the same file write used at daemon startup and by zero-debounce requests.
    pub(super) fn write(&self) {
        let system = self.server.attr("system").unwrap();
        self.api
            .method("write_snapshot", &[&self.server, &system])
            .unwrap();
    }

    /// Send a request over the fixture listener without holding the interpreter lock.
    pub(super) fn get(&self, path: &str, principal: &str) -> (u16, Vec<u8>) {
        let principal = self.py.text(principal).unwrap();
        let token = self.world.method("tok", &[&principal]).unwrap();
        let token = self.py.decode(&token).unwrap();
        let url = format!("{}/v1/{path}", self.endpoint);
        self.py.native(|| {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(5)))
                .http_status_as_error(false)
                .proxy(None)
                .build()
                .into();
            let mut reply = agent
                .get(&url)
                .header("Authorization", format!("Bearer {token}"))
                .call()
                .unwrap();
            (
                reply.status().as_u16(),
                reply.body_mut().read_to_vec().unwrap(),
            )
        })
    }

    /// Read both on-disk entities at the unchanged client paths.
    pub(super) fn pair(&self) -> (Vec<u8>, Vec<u8>) {
        let body = self.root.path().join("plan.snapshot.json");
        let sig = self.root.path().join("plan.snapshot.json.sig");
        (std::fs::read(body).unwrap(), std::fs::read(sig).unwrap())
    }
}

impl Drop for Fixture<'_> {
    /// Stop the fixture listener and release only its derived test schema.
    fn drop(&mut self) {
        let _ = self.server.method("shutdown", &[]);
        let _ = self.thread.method("join", &[]);
        let _ = self.server.method("server_close", &[]);
        let cleanup = || {
            let conn = self.world.attr("conn")?;
            let db = self.py.module("plangraph.keeper.db_pg")?;
            let schema = db.method("derive_schema", &[&self.world.attr("path")?])?;
            let schema = self.py.decode(&schema)?;
            conn.method(
                "execute",
                &[&self.py.text(&format!("DROP SCHEMA {schema} CASCADE"))?],
            )
        };
        let _ = cleanup();
        let _ = self.world.method("close", &[]);
    }
}

impl Fixture<'_> {
    /// Create a graph that supplies both a claimable lane and the archive's open question.
    pub(super) fn seed(&self, question: bool) {
        let util = self.py.module("keeper_util").unwrap();
        let items = self.py.json(&[("TASK", Vec::<String>::new())]).unwrap();
        let seed = util.attr("seed").unwrap();
        let kind = self.py.text("question").unwrap();
        let operator = self.py.json(&true).unwrap();
        let kwargs = [("kind", &kind), ("operator", &operator)];
        seed.call(&[&self.world, &items], if question { &kwargs } else { &[] })
            .unwrap();
    }

    /// Exercise the installed client paths with a distinct, absent fallback file.
    pub(super) fn idle_consumers(&self, captured: &serde_json::Value) {
        use std::io::Write;
        let dir = self.root.path();
        let mut config = tempfile::NamedTempFile::new_in(dir).unwrap();
        config
            .write_all(br#"{"snapshot":"client-fallback.json"}"#)
            .unwrap();
        let mut token_file = tempfile::NamedTempFile::new_in(dir).unwrap();
        let router = self.py.text("router").unwrap();
        let token = self.world.method("tok", &[&router]).unwrap();
        token_file
            .write_all(self.py.decode(&token).unwrap().as_bytes())
            .unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let run = |args: &[&str], url: &str| {
            let mut command = crate::test_python::command();
            command
                .current_dir(&root)
                .args(args)
                .env("PG_CONFIG", config.path())
                .env("PG_TOKEN_FILE", token_file.path())
                .env("PG_URL", url)
                .env_remove("PLANGRAPH_LIVE_AGENTS");
            self.py.native(|| {
                pg_worker_core::test_process::execute(
                    &command,
                    std::time::Instant::now() + Duration::from_secs(20),
                    pg_worker_core::test_process::Streams::Capture,
                )
                .unwrap()
            })
        };
        let path = |name| dir.join(name).to_str().unwrap().to_owned();
        let questions = path("questions.md");
        let answers = path("answers.md");
        let decisions = path("decisions.md");
        std::fs::write(&answers, "# Answers\n").unwrap();
        std::fs::write(&decisions, "# Current decisions\n").unwrap();
        let archive = run(
            &[
                "tools/md_sync.py",
                "--archive-answers",
                "--apply",
                "--project",
                "demo",
                "--questions-out",
                &questions,
                "--token-file",
                token_file.path().to_str().unwrap(),
            ],
            &self.endpoint,
        );
        assert!(
            archive.status.success(),
            "{}",
            String::from_utf8_lossy(&archive.stderr)
        );
        assert!(
            std::fs::read_to_string(&questions)
                .unwrap()
                .contains("Q-TASK")
                || std::fs::read_to_string(&questions)
                    .unwrap()
                    .contains("title TASK")
        );
        let plan = run(
            &[
                "tools/md_sync.py",
                "--dry-run",
                "--questions",
                &questions,
                "--answers",
                &answers,
                "--decisions",
                &decisions,
                "--token-file",
                token_file.path().to_str().unwrap(),
            ],
            &self.endpoint,
        );
        assert!(
            plan.status.success(),
            "{}",
            String::from_utf8_lossy(&plan.stderr)
        );

        let live = path("live.html");
        let control = path("unreachable.html");
        let args = ["-m", "plangraph.keeper.cli", "render", "--cdn", "--out"];
        let render = run(&[args.as_slice(), &[&live]].concat(), &self.endpoint);
        assert!(
            render.status.success(),
            "{}",
            String::from_utf8_lossy(&render.stderr)
        );
        assert!(!String::from_utf8_lossy(&render.stderr).contains("READ-ONLY fallback"));
        let document = std::fs::read_to_string(&live).unwrap();
        let (_, embedded) = document.split_once("id=\"snapshot-data\">").unwrap();
        let snapshot: serde_json::Value =
            serde_json::from_str(embedded.split_once("</script>").unwrap().0).unwrap();
        for field in ["head", "head_seq", "generated"] {
            assert_eq!(snapshot[field], captured[field]);
        }
        let unavailable = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = unavailable.local_addr().unwrap();
        drop(unavailable);
        let failed = run(
            &[args.as_slice(), &[&control]].concat(),
            &format!("http://{address}"),
        );
        assert!(!failed.status.success());
        assert!(!std::path::Path::new(&control).exists());
    }
}

/// Record native timing on the isolated libtest child without capturing other tests.
pub(super) struct TimingCapture {
    saved: std::os::fd::OwnedFd,
    file: tempfile::NamedTempFile,
}

impl TimingCapture {
    /// Attach stderr to a private file while native callbacks run.
    pub(super) fn start() -> Self {
        use std::os::fd::{AsRawFd, FromRawFd};
        let file = tempfile::NamedTempFile::new().unwrap();
        let saved = unsafe { libc::dup(libc::STDERR_FILENO) };
        assert!(saved >= 0);
        let saved = unsafe { std::os::fd::OwnedFd::from_raw_fd(saved) };
        assert!(unsafe { libc::dup2(file.as_raw_fd(), libc::STDERR_FILENO) } >= 0);
        Self { saved, file }
    }

    /// Read the records already written to the private capture.
    pub(super) fn text(&self) -> String {
        std::fs::read_to_string(self.file.path()).unwrap()
    }
}

impl Drop for TimingCapture {
    /// Restore the child's diagnostic channel even if an assertion fails.
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        unsafe { libc::dup2(self.saved.as_raw_fd(), libc::STDERR_FILENO) };
    }
}
