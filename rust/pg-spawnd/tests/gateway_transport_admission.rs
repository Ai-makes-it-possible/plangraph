#![cfg(unix)]

#[path = "common/binary.rs"]
mod binary;
#[path = "gateway_transport_admission/catalog.rs"]
mod catalog;
mod common;
#[path = "gateway_transport_admission/resume.rs"]
mod resume;
#[path = "gateway_transport_admission/routing.rs"]
mod routing;

use common::{ChildGuard, McpClient, TempDir};
use pg_worker_core::executable_test_support::write_executable;
use pg_worker_core::run::{
    group::{Confinement, SystemLauncher},
    record::RunRecord,
    slot_bind::LAUNCH_STARTED,
    supervise::{self, Admission, Admit, Config, Permit, RunSpec, Runtime},
};
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

struct Fixture {
    client: McpClient,
    _server: ChildGuard,
    state: TempDir,
}

impl Fixture {
    /// Configure the real socket dispatcher with local routing and rendering fixtures.
    fn new(model: &str, executable: &str, rendered_model: &str) -> Self {
        let state = TempDir::new();
        let dir = state.path();
        let route = dir.join("route");
        let render = dir.join("render");
        let program = dir.join(executable);
        let leg = json!({
            "id":"fixture", "harness":"opencode", "model":model,
            "family":"muse", "roles":["implement"],
        });
        let plan = json!({"first_leg":leg,"legs":[leg]});
        let spec = json!({
            "argv":[program,"run","--model",rendered_model], "cwd":dir,
            "env":{}, "stdin":null,
        });
        marker_script(&route, "routed", Some(&plan));
        marker_script(&render, "rendered", Some(&spec));
        marker_script(&program, "launched", None);
        let socket = dir.join("socket");
        let child = Command::new(binary::spawnd())
            .args(["serve", "--no-scope", "--socket"])
            .arg(&socket)
            .arg("--state")
            .arg(dir)
            .env("PG_SPAWND_ADAPTER", route)
            .env("PG_SPAWND_LAUNCH_CMD", render)
            .env("PLANGRAPH_RELIABILITY_LEG_REF", "off")
            .env("META_API_KEY", "fixture")
            .env("TOKIO_WORKER_THREADS", "1")
            .spawn()
            .unwrap();
        let server = ChildGuard { child };
        let mut client = McpClient::connect(&socket);
        client.initialize();
        Self {
            client,
            _server: server,
            state,
        }
    }

    /// Submit one ordinary request to the socket's tool entry point.
    fn call(&mut self, verb: &str, selector: Value) -> Value {
        let mut args = json!({"card":{"estimate_tokens":1000}});
        if verb == "spawn" {
            args["prompt"] = json!("fixture prompt");
            args["wait_seconds"] = json!(5);
        }
        args.as_object_mut()
            .unwrap()
            .extend(selector.as_object().unwrap().clone());
        self.client.request(
            "tools/call",
            json!({"name":format!("plangraph_agent_{verb}"),"arguments":args}),
        )
    }

    /// Assert a typed refusal occurred before a child could produce output.
    fn assert_refused(&self, reply: &Value) {
        assert_eq!(
            reply["error"]["data"]["reason"], "gateway_transport_disabled",
            "{reply}"
        );
        assert!(!self.state.path().join("launched").exists());
        let runs = self.state.path().join("runs");
        if let Ok(entries) = fs::read_dir(runs) {
            assert!(entries.into_iter().next().is_none());
        }
    }
}

/// Emit a fixture response after recording whether the production code called it.
fn marker_script(file: &Path, marker: &str, response: Option<&Value>) {
    let marker = file.parent().unwrap().join(marker);
    let mut body = format!("#!/bin/sh\nprintf '1' > '{}'\n", marker.display());
    if let Some(response) = response {
        if file.file_name().unwrap() == "render" {
            body.push_str("cat >/dev/null\n");
        }
        body.push_str(&format!("printf '%s' '{response}'\n"));
    }
    write_executable(file, body);
}

/// Permanently refused raw selectors cannot reach routing even with a credential.
#[test]
fn disabled_raw_transport_refuses_before_the_route_adapter() {
    for (verb, selector) in [
        ("route", json!({"model":"meta/muse-ember-1.1"})),
        ("spawn", json!({"leg":"console-meta/muse-spark"})),
        ("spawn", json!({"harness":"Muse"})),
    ] {
        let mut fixture = Fixture::new(
            "opencode-go/muse-ember",
            "opencode",
            "opencode-go/muse-ember",
        );
        let reply = fixture.call(verb, selector);
        fixture.assert_refused(&reply);
        assert!(!fixture.state.path().join("routed").exists());
        assert!(!fixture.state.path().join("rendered").exists());
    }
}

/// An installed CLI pin is refused before the compatibility adapter sees the brief.
#[test]
fn disabled_installed_spawn_pin_refuses_before_the_adapter() {
    let state = TempDir::new();
    let adapter = state.path().join("adapter");
    marker_script(&adapter, "called", None);
    for (flag, model) in [
        ("--model", "meta/muse-ember-1.1"),
        ("--leg", "console-meta/muse-spark"),
    ] {
        let output = Command::new(binary::spawnd())
            .args([
                "spawn",
                "--card",
                "{\"estimate_tokens\":1000}",
                flag,
                model,
                "--",
                "fixture brief",
            ])
            .env("PG_SPAWND_INSTALLED_LAUNCHER", "1")
            .env("PG_SPAWND_ADAPTER", &adapter)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("gateway_transport_disabled"),
            "{output:?}"
        );
        assert!(!state.path().join("called").exists());
    }
}

/// Check the selected and rendered transport on the live native spawn path.
#[test]
fn disabled_native_transport_never_reaches_the_child() {
    let go = "opencode-go/muse-ember";
    for (selected, program, rendered, renderer_called) in [
        (
            "meta/muse-ember-1.1",
            "opencode",
            "meta/muse-ember-1.1",
            false,
        ),
        (go, "muse", go, true),
        (go, "opencode", "meta_api/muse-ember-1.1", true),
    ] {
        let mut fixture = Fixture::new(selected, program, rendered);
        let reply = fixture.call("spawn", json!({}));
        fixture.assert_refused(&reply);
        assert_eq!(
            fixture.state.path().join("rendered").exists(),
            renderer_called
        );
    }
    for model in [go, "openrouter/meta-llama/llama-fixture"] {
        let mut fixture = Fixture::new(model, "opencode", model);
        let reply = fixture.call("spawn", json!({}));
        assert!(reply.get("error").is_none(), "{reply}");
        assert!(fixture.state.path().join("launched").exists());
    }
}

struct Release(Arc<AtomicBool>);

impl Drop for Release {
    /// Witness the same permit cleanup that normal or cancelled runs use.
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

struct Retarget {
    client: PathBuf,
    released: Arc<AtomicBool>,
}

impl Admission for Retarget {
    /// Simulate the installed executable changing while the run waits for a worker.
    fn acquire(&self, _: &str, _: &AtomicBool) -> Admit {
        fs::remove_file(&self.client).unwrap();
        symlink("muse", &self.client).unwrap();
        Admit::Granted(Permit::new(Release(self.released.clone())))
    }

    /// Exercise the durable launch marker used by bound worker slots.
    fn marks_launch(&self) -> bool {
        true
    }
}

/// A retargeted executable is refused before writing a launch marker.
#[test]
fn queued_executable_retarget_refuses_and_releases_the_worker() {
    let state = TempDir::new();
    let cwd = state.path();
    let client = cwd.join("client");
    marker_script(&cwd.join("opencode"), "allowed", None);
    marker_script(&cwd.join("muse"), "launched", None);
    symlink("opencode", &client).unwrap();
    let released = Arc::new(AtomicBool::new(false));
    let rt = Runtime::with(
        Config {
            state_dir: cwd.into(),
            confinement: Confinement::Plain,
            ..Config::default()
        },
        Arc::new(Retarget {
            client: client.clone(),
            released: released.clone(),
        }),
        Arc::new(SystemLauncher),
    );
    let spec = RunSpec {
        run_id: "run-test".into(),
        job_id: "job-test".into(),
        program: client.into(),
        args: vec![],
        cwd: cwd.into(),
        env: vec![],
        stdin: None,
        base: serde_json::from_value(json!({"role":"implement"})).unwrap(),
        events: vec![],
        finish: None,
        allow_shas: Default::default(),
    };
    supervise::start(&rt, spec).unwrap().join().unwrap();
    let record = RunRecord::read(cwd, "run-test").unwrap().to_value();
    assert!(released.load(Ordering::SeqCst));
    assert!(record.get(LAUNCH_STARTED).is_none(), "{record}");
    assert_eq!(record["reason"], "gateway_transport_disabled", "{record}");
    assert!(!cwd.join("launched").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn worker_resolves_relative_path_in_child_and_ignores_parent_path_when_unset() {
    const FIXTURE: &str = "PG_WORKER_PATH_FIXTURE";
    let Some(root) = std::env::var_os(FIXTURE) else {
        let root = TempDir::new();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .current_dir(root.path())
            .env(FIXTURE, root.path())
            .env("PATH", root.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    };
    let root = Path::new(&root);
    let cwd = root.join("checkout");
    fs::create_dir(&cwd).unwrap();
    fs::create_dir(cwd.join("tools")).unwrap();
    fs::create_dir(root.join("tools")).unwrap();
    marker_script(&root.join("allowed"), "daemon-launched", None);
    marker_script(&cwd.join("muse"), "checkout-launched", None);
    symlink("allowed", root.join("client")).unwrap();
    symlink("../allowed", root.join("tools/client")).unwrap();
    symlink("muse", cwd.join("client")).unwrap();
    symlink("../muse", cwd.join("tools/client")).unwrap();
    symlink(cwd.join("muse"), root.join("true")).unwrap();
    let rt = Runtime::with(
        Config {
            state_dir: root.into(),
            confinement: Confinement::Plain,
            ..Config::default()
        },
        Arc::new(supervise::NoLimit),
        Arc::new(SystemLauncher),
    );
    let mut outcomes = Vec::new();
    for (index, search) in [Some("."), Some(""), Some("tools"), None]
        .into_iter()
        .enumerate()
    {
        let run_id = format!("run-path{index}");
        let spec = RunSpec {
            job_id: format!("job-path{index}"),
            run_id: run_id.clone(),
            program: if search.is_some() { "client" } else { "true" }.into(),
            args: vec![],
            cwd: cwd.clone(),
            env: search
                .into_iter()
                .map(|path| ("PATH".into(), path.into()))
                .collect(),
            stdin: None,
            base: serde_json::from_value(json!({"role":"implement"})).unwrap(),
            events: vec![],
            finish: None,
            allow_shas: Default::default(),
        };
        supervise::start(&rt, spec).unwrap().join().unwrap();
        let record = RunRecord::read(root, &run_id).unwrap().to_value();
        outcomes.push(record[if search.is_some() { "reason" } else { "status" }].clone());
    }
    let mut expected = vec![json!("gateway_transport_disabled"); 3];
    expected.push(json!("completed"));
    assert_eq!(outcomes, expected);
    assert!(!cwd.join("checkout-launched").exists());
    assert!(!root.join("daemon-launched").exists());
}
