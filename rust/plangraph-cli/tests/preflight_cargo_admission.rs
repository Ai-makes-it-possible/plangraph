#![cfg(target_os = "linux")]

#[path = "../../test_support/python.rs"]
mod test_python;

use pg_worker_core::git_test_support;
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{BufRead, BufReader},
    os::unix::{
        fs::{symlink, PermissionsExt},
        process::CommandExt,
    },
    path::Path,
    process::{Child, ExitStatus, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

struct Fixture {
    dir: tempfile::TempDir,
    base: String,
    head: String,
}

impl Fixture {
    /// Create a repository with stub tool checks and a barrier-controlled Cargo.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for subdir in ["bin", "rust", "tools/checks/split"] {
            fs::create_dir_all(root.join(subdir)).unwrap();
        }
        fs::copy(
            checkout.join("tools/preflight.py"),
            root.join("tools/preflight.py"),
        )
        .unwrap();
        symlink(
            checkout.join("tools/pgtest.py"),
            root.join("tools/pgtest.py"),
        )
        .unwrap();
        symlink(checkout.join("src"), root.join("src")).unwrap();
        for tool in [
            "split/scrub_check.py",
            "check_file_size.py",
            "check_changelog_docs.py",
            "ci_commit_gate.py",
            "skill-rules.py",
        ] {
            fs::write(root.join("tools/checks").join(tool), "").unwrap();
        }
        fs::copy(
            checkout.join("tools/check_new_code_lang.py"),
            root.join("tools/checks/check_new_code_lang.py"),
        )
        .unwrap();
        script(
            &root.join("bin/pg-spawnd"),
            r#"
if [ "$2" = build-target ]; then
    printf '%s\n' "$FIXTURE_PLACEMENT"
fi
"#,
        );
        script(
            &root.join("bin/cargo"),
            r#"
case "$1" in
    fmt) exit 0 ;;
    build|clippy|test) ;;
    *) exit 99 ;;
esac
printf '%s\n' "$$" >> "$FIXTURE_ROOT/$FIXTURE_REQUEST.children"
if [ "$FIXTURE_BLOCK" = "$1" ]; then
    while [ ! -f "$FIXTURE_ROOT/$FIXTURE_REQUEST.release" ]; do sleep 0.02; done
fi
if [ "$1" = build ]; then
    case " $* " in
        *" --bin plangraph "*) name=plangraph ;;
        *) name=pg-policy ;;
    esac
    artifact="$CARGO_TARGET_DIR/debug/$name"
    mkdir -p "$(dirname "$artifact")"
    printf '#!/bin/sh\n[ "$FIXTURE_REQUEST" = "%s" ]\n' "$FIXTURE_REQUEST" > "$artifact"
    chmod +x "$artifact"
    printf '{"reason":"compiler-artifact","target":{"name":"%s","kind":["bin"]},"executable":"%s"}\n' "$name" "$artifact"
fi
"#,
        );
        git(root, &["init", "-qb", "main"]);
        git(root, &["commit", "--allow-empty", "-qm", "base"]);
        let base = git(root, &["rev-parse", "HEAD"]);
        fs::write(
            root.join("rust/Cargo.toml"),
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        git(root, &["add", "rust/Cargo.toml"]);
        git(root, &["commit", "-qm", "head"]);
        let head = git(root, &["rev-parse", "HEAD"]);
        Self { dir, base, head }
    }

    /// Start the real CLI with an independently movable candidate ref.
    fn start(&self, name: &str, block: &str, revision: &str) -> Run {
        self.start_mode(name, block, revision, true)
    }

    /// Select lane or local mode while retaining the same target and fixture controls.
    fn start_mode(&self, name: &str, block: &str, revision: &str, lane: bool) -> Run {
        let root = self.dir.path();
        let target = root.join("cargo-target");
        let mut command = test_python::command();
        let path = command
            .get_envs()
            .find(|(key, _)| *key == "PATH")
            .unwrap()
            .1
            .unwrap();
        let path = env::join_paths(std::iter::once(root.join("bin")).chain(env::split_paths(path)))
            .unwrap();
        let interpreter = command.get_program().to_owned();
        let mut child = command
            .current_dir(root)
            .process_group(0)
            .arg("tools/preflight.py")
            .args(["--base", &self.base, "--head", revision, "--fail-fast"])
            .args(lane.then_some("--lane"))
            .env("HOME", root)
            .env("PATH", path)
            .env("PREFLIGHT_PYTHON", interpreter)
            .env("PREFLIGHT_TOOLS_DIR", root.join("tools/checks"))
            .env("PLANGRAPH_CI_BIN", env!("CARGO_BIN_EXE_plangraph"))
            .env("PLANGRAPH_CARGO_TARGET_DIR", &target)
            .env("FIXTURE_ROOT", root)
            .env("FIXTURE_REQUEST", name)
            .env("FIXTURE_BLOCK", block)
            .env(
                "FIXTURE_PLACEMENT",
                json!({"schema": 1, "primary": target, "mount": null,
                "device": null, "inode": null, "samples": null, "skipped": [],
                "free_bytes": null, "total_bytes": null})
                .to_string(),
            )
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stderr = child.stderr.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (sender, rows) = mpsc::channel();
        let diagnostics = thread::spawn(move || {
            let mut text = String::new();
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let Some(json) = line.strip_prefix("PREFLIGHT_LEASE ") {
                    let _ = sender.send(serde_json::from_str::<Value>(json).unwrap());
                }
                text.push_str(&line);
                text.push('\n');
            }
            text
        });
        let output = thread::spawn(move || std::io::read_to_string(stdout).unwrap());
        Run {
            child,
            rows,
            diagnostics: Some(diagnostics),
            output: Some(output),
        }
    }

    /// Move the named ref to the requested commit.
    fn point(&self, name: &str, commit: &str) {
        git(
            self.dir.path(),
            &["update-ref", &format!("refs/heads/{name}"), commit],
        );
    }

    /// Let the compiler attempt exit normally.
    fn release(&self, name: &str) {
        fs::write(self.dir.path().join(format!("{name}.release")), "").unwrap();
    }
}

/// Install a fixture executable.
fn script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\nset -eu\n{body}")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Run a fixture Git command with production hooks isolated.
fn git(root: &Path, args: &[&str]) -> String {
    let output = git_test_support::command(root).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

struct Run {
    child: Child,
    rows: Receiver<Value>,
    diagnostics: Option<thread::JoinHandle<String>>,
    output: Option<thread::JoinHandle<String>>,
}

impl Run {
    /// Read the next live receipt before allowing the fixture to continue.
    fn row(&self, phase: &str, reason: &str) -> Value {
        let row = self
            .rows
            .recv_timeout(Duration::from_secs(12))
            .unwrap_or_else(|err| panic!("expected {phase}/{reason}: {err}"));
        assert_eq!(row["version"], 1, "{row}");
        assert_eq!(row["phase"], phase, "{row}");
        assert_eq!(row["reason"], reason, "{row}");
        row
    }

    /// Reap the CLI and retain its diagnostics for assertions on its result.
    fn finish(mut self) -> (ExitStatus, Vec<Value>, String) {
        let status = self.child.wait().unwrap();
        let mut detail = self.output.take().unwrap().join().unwrap();
        detail.push_str(&self.diagnostics.take().unwrap().join().unwrap());
        (status, self.rows.try_iter().collect(), detail)
    }
}

impl Drop for Run {
    /// Stop lingering fixture processes when an assertion fails.
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            // SAFETY: the unreaped child owns its fixture process-group ID.
            unsafe { libc::kill(-(self.child.id() as i32), libc::SIGTERM) };
            let _ = self.child.wait();
        }
    }
}

/// Verify compiler intervals at the actual local/lane preflight entry point.
#[test]
fn two_preflights_share_one_compiler_without_counting_waiters() {
    let fixture = Fixture::new();
    let first = fixture.start("first", "build", &fixture.head);
    let active = first.row("active", "spawned");
    assert_eq!(active["step"], "policy_build");
    assert_eq!(active["target_class"], "policy");
    assert_eq!(active["base"], fixture.base);
    assert_eq!(active["head"], fixture.head);
    assert!(active["pid"].as_u64().unwrap() > 0);
    let second = fixture.start("second", "build", &fixture.head);
    let wait = second.row("wait", "target_busy");
    assert_eq!(wait["target_id"], active["target_id"]);
    assert_ne!(wait["request_id"], active["request_id"]);
    for field in ["pid", "child_exit_ns", "exit_code"] {
        assert!(wait[field].is_null());
    }
    assert!(second
        .rows
        .recv_timeout(Duration::from_millis(125))
        .is_err());
    assert!(!fixture.dir.path().join("second.children").exists());
    fixture.release("first");
    let end = first.row("terminal", "completed");
    assert_eq!(end["request_id"], active["request_id"]);
    assert_eq!(end["pid"], active["pid"]);
    assert_eq!(end["exit_code"], 0);
    let next = second.row("active", "spawned");
    assert_eq!(next["request_id"], wait["request_id"]);
    assert!(end["child_exit_ns"].as_u64().unwrap() <= next["at_ns"].as_u64().unwrap());
    fixture.release("second");
    let end = second.row("terminal", "completed");
    assert_eq!(end["request_id"], wait["request_id"]);
    for check in [first, second] {
        let (status, rows, detail) = check.finish();
        assert!(status.success(), "{detail}");
        let compiler = match rows.as_slice() {
            [wait, active, terminal] if wait["phase"] == "wait" => {
                assert_eq!(wait["reason"], "target_busy");
                assert_eq!(wait["request_id"], active["request_id"]);
                [active, terminal]
            }
            [active, terminal] => [active, terminal],
            _ => panic!("unexpected Rust receipts: {detail}"),
        };
        assert_eq!(compiler[0]["step"], "rust");
        assert_eq!(compiler[0]["phase"], "active");
        assert_eq!(compiler[1]["reason"], "completed");
        assert_eq!(compiler[0]["request_id"], compiler[1]["request_id"]);
    }
}

/// Both a waiting and a running stale check leave the target reusable.
#[test]
fn stale_preflight_releases_admission_with_terminal_receipt() {
    let fixture = Fixture::new();
    fixture.point("running", &fixture.head);
    fixture.point("queued", &fixture.head);
    let running = fixture.start("running", "build", "running");
    let active = running.row("active", "spawned");
    let queued = fixture.start("queued", "", "queued");
    let wait = queued.row("wait", "target_busy");
    fixture.point("queued", &fixture.base);
    let end = queued.row("terminal", "stale_head");
    assert_eq!(end["request_id"], wait["request_id"]);
    assert!(end["pid"].is_null());
    let (status, rows, detail) = queued.finish();
    assert!(!status.success(), "{detail}");
    assert!(rows.is_empty(), "{detail}");
    assert!(!fixture.dir.path().join("queued.children").exists());
    fixture.point("running", &fixture.base);
    let end = running.row("terminal", "stale_head");
    assert_eq!(end["request_id"], active["request_id"]);
    assert_eq!(end["pid"], active["pid"]);
    assert!(end["child_exit_ns"].is_u64());
    assert!(end["exit_code"].as_i64().unwrap() < 0);
    let pid = end["pid"].as_u64().unwrap();
    assert!(!Path::new("/proc").join(pid.to_string()).exists());
    let (status, rows, detail) = running.finish();
    assert!(!status.success(), "{detail}");
    assert!(rows.is_empty(), "{detail}");
    let next = fixture.start("next", "", &fixture.head);
    let (status, rows, detail) = next.finish();
    assert!(status.success(), "{detail}");
    assert_eq!(rows[0]["target_id"], active["target_id"]);
    assert_eq!(rows[1]["reason"], "completed");
}

/// A local train test receives a staged CLI and the build uses the primary lease.
#[test]
fn train_fixture_build_uses_the_preflight_admission() {
    let fixture = Fixture::new();
    let root = fixture.dir.path();
    fs::create_dir(root.join("tests")).unwrap();
    fs::write(root.join("tests/test_hooks_prepush_paths.py"), "").unwrap();
    fs::write(
        root.join("tools/checks/affected_tests.py"),
        r#"import json, os, subprocess, sys
if "--run" in sys.argv:
    raise SystemExit(subprocess.call([os.environ["PLANGRAPH_TEST_CLI"]]))
print(json.dumps({"tests": ["tests/test_hooks_prepush_paths.py"]}))
"#,
    )
    .unwrap();
    let (status, rows, detail) = fixture
        .start_mode("local", "", &fixture.head, false)
        .finish();
    assert!(status.success(), "{detail}");
    let train = rows
        .iter()
        .filter(|row| row["step"] == "train_cli_build")
        .collect::<Vec<_>>();
    assert_eq!(train.len(), 2, "{detail}");
    assert_eq!(train[0]["phase"], "active");
    assert_eq!(train[1]["reason"], "completed");
    assert_eq!(train[0]["request_id"], train[1]["request_id"]);
    assert_eq!(train[0]["target_id"], rows[0]["target_id"]);
}

/// A broken lock refuses Cargo and leaves independent policy checks runnable.
#[test]
fn unusable_policy_lease_reports_a_pre_spawn_refusal() {
    let fixture = Fixture::new();
    let root = fixture.dir.path();
    let lock = pg_worker_core::cargo_cache::lease_lock_path(&root.join("cargo-target")).unwrap();
    fs::create_dir(lock).unwrap();
    fs::write(
        root.join("tools/checks/check_changelog_docs.py"),
        "print('independent policy check ran')\n",
    )
    .unwrap();
    let run = fixture.start("broken", "", &fixture.head);
    let row = run.row("terminal", "admission_failed");
    assert_eq!(row["step"], "policy_build");
    for field in ["pid", "child_exit_ns", "exit_code"] {
        assert!(row[field].is_null(), "{row}");
    }
    let (status, rows, detail) = run.finish();
    assert!(!status.success(), "{detail}");
    assert!(rows.is_empty(), "{detail}");
    assert!(
        detail.contains("pg-policy build: cargo lease unavailable"),
        "{detail}"
    );
    assert!(detail.contains("independent policy check ran"), "{detail}");
    assert!(!root.join("broken.children").exists());
}
