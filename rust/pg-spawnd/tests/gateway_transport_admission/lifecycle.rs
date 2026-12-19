use super::*;
use pg_worker_core::{
    executable_test_support::write_executable,
    run::{
        group::{Confinement, SystemLauncher},
        record::{new_job_id, new_run_id, RunRecord},
        slot_bind::LAUNCH_STARTED,
        supervise::{self, Admission, Admit, Config, Permit, RunSpec, Runtime},
    },
};
use serde_json::json;
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

struct Worker {
    path: PathBuf,
    ready: PathBuf,
    released: Arc<AtomicBool>,
}

struct Release(Arc<AtomicBool>);

impl Drop for Release {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl Admission for Worker {
    fn acquire(&self, _: &str, _: &AtomicBool) -> Admit {
        fs::rename(&self.ready, &self.path).unwrap();
        Admit::Granted(Permit::new(Release(self.released.clone())))
    }

    fn marks_launch(&self) -> bool {
        true
    }
}

#[test]
fn queued_review_revalidates_when_the_worker_is_granted() {
    const FIXTURE: &str = "PG_REVIEW_WORKER_REVALIDATION";
    let Some(dir) = std::env::var_os(FIXTURE) else {
        let dir = tempfile::tempdir().unwrap();
        let adapter = dir.path().join("route-adapter");
        write_executable(
            &adapter,
            "#!/bin/sh\ncat \"$PG_REVIEW_WORKER_REVALIDATION/route.json\"\n",
        );
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(FIXTURE, dir.path())
            .env("PG_SPAWND_ADAPTER", adapter)
            .env("PLANGRAPH_RELIABILITY_LEG_REF", "off")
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
    let state = Path::new(&dir);
    let initial = json!({
        "id":"fixture","model":"opencode-go/first","harness":"opencode",
        "provider_id":"opencode-go","executable":"opencode","roles":["review"],"family":"fixture"
    });
    let route = state.join("route.json");
    let ready = state.join("ready.json");
    let program = state.join("review-client");
    write_executable(&program, "#!/bin/sh\nprintf 'started' > marker\n");
    let args = json!({"card":{"estimate_tokens":1000},"prompt":"review fixture","role":"review","no_fallthrough":true});
    let mut results = Vec::new();
    for (field, value, reason) in [
        (
            "model",
            json!("opencode-go/changed"),
            Some("conflicting_binding"),
        ),
        (
            "provider_id",
            json!("meta"),
            Some("gateway_transport_disabled"),
        ),
        (
            "executable",
            json!("new-opencode"),
            Some("conflicting_binding"),
        ),
        ("roles", json!(["research"]), Some("role_ineligible")),
        ("expires", json!(4102444800_u64), Some("leg_disabled")),
        ("expires", json!(1), None),
    ] {
        let write_route =
            |path, row| fs::write(path, json!({"first_leg":row,"legs":[row]}).to_string()).unwrap();
        write_route(&route, &initial);
        let mut current = initial.clone();
        current[field] = value;
        if field == "expires" {
            current["disabled"] = json!("operator hold");
        }
        write_route(&ready, &current);
        let released = Arc::new(AtomicBool::new(false));
        let runtime = Runtime::with(
            Config {
                state_dir: state.into(),
                confinement: Confinement::Plain,
                ..Config::default()
            },
            Arc::new(Worker {
                path: route.clone(),
                ready: ready.clone(),
                released: released.clone(),
            }),
            Arc::new(SystemLauncher),
        );
        let run_id = new_run_id();
        let finish = super::hook_with_group(
            args.as_object().unwrap().clone(),
            initial.clone(),
            1,
            None,
            Default::default(),
            None,
            None,
        );
        let finish =
            dispatch_resume::launch_guard(finish, args.as_object().unwrap(), &initial, "review");
        let spec = RunSpec {
            run_id: run_id.clone(),
            job_id: new_job_id(),
            program: program.as_os_str().into(),
            args: vec![],
            cwd: state.into(),
            env: vec![],
            stdin: None,
            base: json!({"role":"review","attempts":[{"leg":initial,"status":"running"}]})
                .as_object()
                .unwrap()
                .clone(),
            events: vec![],
            finish: Some(finish),
            allow_shas: Default::default(),
        };
        supervise::start(&runtime, spec).unwrap().join().unwrap();
        let actual = RunRecord::read(state, &run_id).unwrap().to_value();
        let marker = state.join("marker");
        results.push((
            actual["reason"].clone(),
            actual.get(LAUNCH_STARTED).is_some(),
            marker.exists(),
        ));
        if marker.exists() {
            fs::remove_file(marker).unwrap();
        }
        assert!(released.load(Ordering::SeqCst));
        if let Some(reason) = reason {
            assert_eq!(
                results.last(),
                Some(&(json!(reason), false, false)),
                "{field}: {actual}"
            );
        } else {
            assert!(results.last().is_some_and(|(_, began, ran)| *began && *ran));
        }
    }
}
