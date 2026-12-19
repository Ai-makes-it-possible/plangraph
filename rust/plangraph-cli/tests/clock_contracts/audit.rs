use crate::{python, Clock};
use pyo3::{prelude::*, types::PyDict};
use std::{
    fs::{self, File},
    process::{Command, Output},
};

struct Checkout {
    root: tempfile::TempDir,
    first: String,
    second: String,
}

impl Checkout {
    /// Build both commits before installing observers in a private repository.
    fn new() -> Self {
        let mut checkout = Self {
            root: tempfile::tempdir().unwrap(),
            first: String::new(),
            second: String::new(),
        };
        checkout.git(&["init", "-b", "main"]);
        checkout.git(&["commit", "--allow-empty", "-m", "first"]);
        checkout.first = checkout.git(&["rev-parse", "HEAD"]);
        checkout.git(&["commit", "--allow-empty", "-m", "second"]);
        checkout.second = checkout.git(&["rev-parse", "HEAD"]);
        fs::create_dir(checkout.root.path().join("audit")).unwrap();
        checkout
    }

    fn git(&self, args: &[&str]) -> String {
        stdout(
            Command::new("git")
                .current_dir(self.root.path())
                .args([
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.invalid",
                ])
                .args(args)
                .env("BASH_FUNC_setsid%%", "() { return 0; }")
                .output()
                .unwrap(),
        )
    }

    fn install_hook(&self, interpreter: &str, version: u32) {
        let state = self.root.path().join("audit");
        let runtime = state.join("head-audit.py");
        let hook = self.root.path().join(".git/hooks/post-checkout");
        python(|py| {
            let fields = PyDict::new(py);
            fields.set_item("version", version)?;
            let body: String = py
                .import("plangraph.fleet_sync.drift")?
                .getattr("_audit_stub")?
                .call(
                    (
                        interpreter,
                        runtime.to_str().unwrap(),
                        state.to_str().unwrap(),
                        "post-checkout",
                    ),
                    Some(&fields),
                )?
                .extract()?;
            pg_worker_core::executable_test_support::write_executable(
                &hook,
                body.replacen("#!/bin/sh", "#!/bin/bash", 1),
            );
            Ok(())
        });
    }
}

fn stdout(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Four inherited flock descriptors limit the number of stalled audit workers.
#[test]
fn stalled_log_runtime_count_is_capped() {
    let checkout = Checkout::new();
    checkout.install_hook("fixture-python", 3);
    let marker = checkout.root.path().join(".git/hooks/head-audit-last-main");
    let mut held = Vec::new();
    let clock = Clock::default();
    for slot in 0..4 {
        let head = if slot % 2 == 0 {
            &checkout.first
        } else {
            &checkout.second
        };
        checkout.git(&["checkout", "--detach", head]);
        assert!(fs::read_to_string(&marker).unwrap().contains(head));
        let path = checkout
            .root
            .path()
            .join(format!(".git/hooks/head-audit-slot-{slot}"));
        let lock = File::create(path).unwrap();
        lock.lock().unwrap();
        held.push(lock);
    }
    let previous = fs::read(&marker).unwrap();
    for _ in 0..6 {
        clock.advance(10);
        checkout.git(&["checkout", "--detach", &checkout.first]);
        assert_eq!(fs::read(&marker).unwrap(), previous);
        clock.advance(10);
        checkout.git(&["checkout", "--detach", &checkout.second]);
        assert_eq!(fs::read(&marker).unwrap(), previous);
    }
    assert_eq!(clock.millis(), 120);
    drop(held.pop());
    checkout.git(&["checkout", "--detach", &checkout.first]);
    assert_ne!(fs::read(marker).unwrap(), previous);
}
