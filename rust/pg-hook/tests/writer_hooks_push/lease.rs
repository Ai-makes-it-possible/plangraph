//! Managed Git transport with the native preflight admission commands behind fixture replay.
use super::{configure, run, Fixture, PRIVATE_WORD};
use pg_worker_core::{
    cargo_build_target::{pinned_environment, Placement},
    cargo_cache,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Output, Stdio},
};

const CLI: &str = "PG_FIXTURE_PREFLIGHT_CLI";
const CONTENDED: &str = "PG_FIXTURE_PREFLIGHT_CONTENDED";
const ROW: &str = "PREFLIGHT_LEASE ";

/// Run production admission for both compiler phases after the real protected policy check.
pub(super) fn delegate_preflight(base: &str, head: &str) {
    let Some(cli) = env::var_os(CLI) else { return };
    let root = env::current_dir().unwrap();
    let target = cargo_cache::physical_target(Path::new(
        &env::var_os("PLANGRAPH_CARGO_TARGET_DIR").unwrap(),
    ))
    .unwrap();
    let lock = cargo_cache::lease_lock_path(&target).unwrap();
    let mut environment: BTreeMap<_, _> = ["HOME", "PATH", "XDG_CONFIG_HOME", "XDG_STATE_HOME"]
        .map(|key| (key, env::var(key).unwrap()))
        .into_iter()
        .collect();
    let pin = pinned_environment(&Placement::legacy(target)).unwrap();
    environment.extend(pin);
    let mut begin = Command::new(&cli);
    let begun = request(
        begin.args(["ci", "data", "preflight-begin"]),
        &json!([root, base, head, environment]),
        None,
    );
    assert!(begun.status.success(), "{begun:?}");
    let environment: Value = serde_json::from_slice(&begun.stdout).unwrap();
    let stage = tempfile::tempdir().unwrap();
    let owner = std::process::id();
    let mut policy = Command::new(&cli);
    let mut rust = Command::new(&cli);
    let contention = env::var_os(CONTENDED).is_some().then_some(lock.as_path());
    let policy = request(
        policy.args(["ci", "data", "preflight-policy"]),
        &json!([root, environment, stage.path().join("policy"), owner]),
        contention,
    );
    let rust = request(
        rust.args(["ci", "preflight-process", "cargo", "clippy"]),
        &json!([root, environment, 60, owner]),
        contention,
    );
    let (code, detail, executable): (i32, String, Option<String>) =
        serde_json::from_slice(&policy.stdout)
            .unwrap_or_else(|error| panic!("{error}: {policy:?}"));
    assert!(policy.status.success(), "{policy:?}");
    if code != 0 {
        eprintln!("policy preflight: {detail}");
        std::process::exit(code);
    }
    let executable = executable.expect("native preflight must stage the policy binary");
    assert!(Path::new(&executable).starts_with(stage.path()));
    assert!(Command::new(executable).status().unwrap().success());
    if !rust.status.success() {
        eprint!("{}", String::from_utf8_lossy(&rust.stdout));
        std::process::exit(rust.status.code().unwrap_or(1));
    }
}

/// Send one native request and release the independent holder on its observed wait event.
fn request(command: &mut Command, input: &Value, lock: Option<&Path>) -> Output {
    let mut holder = lock.map(independent_holder);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    for line in BufReader::new(child.stderr.take().unwrap()).lines() {
        let line = line.unwrap();
        eprintln!("{line}");
        if let Some(row) = line.strip_prefix(ROW) {
            let row: Value = serde_json::from_str(row).unwrap();
            if row["phase"] == "wait" && row["reason"] == "target_busy" {
                release(holder.take());
            }
        }
    }
    release(holder.take());
    child.wait_with_output().unwrap()
}

/// Hold the real sidecar in a separate process until the fixture closes its pipe.
fn independent_holder(lock: &Path) -> Child {
    let mut holder = Command::new("flock")
        .args(["--shared", "--nonblock"])
        .arg(lock)
        .args(["sh", "-c", "echo ready; read -r release || :"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = String::new();
    BufReader::new(holder.stdout.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert_eq!(ready.trim_end(), "ready");
    holder
}

/// Reap the fixture holder after it closes the shared lease.
fn release(holder: Option<Child>) {
    if let Some(mut holder) = holder {
        drop(holder.stdin.take());
        assert!(holder.wait().unwrap().success());
    }
}

/// Verify both admissions spawned, reaped and completed against one physical lock.
fn assert_admissions(output: &Output, contended: bool, expected_target: &str, head: &str) {
    let report = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{report}");
    let rows: Vec<Value> = report
        .lines()
        .filter_map(|line| line.strip_prefix(ROW))
        .map(|row| serde_json::from_str(row).unwrap())
        .collect();
    for (step, class) in [("policy_build", "policy"), ("rust", "shared")] {
        let phase: Vec<_> = rows.iter().filter(|row| row["step"] == step).collect();
        let reasons: Vec<_> = phase
            .iter()
            .map(|row| row["reason"].as_str().unwrap())
            .collect();
        let expected: &[&str] = if contended {
            &["target_busy", "spawned", "completed"]
        } else {
            &["spawned", "completed"]
        };
        assert_eq!(reasons, expected, "{report}");
        assert!(phase.iter().all(|row| row["target_id"] == expected_target
            && row["target_class"] == class
            && row["head"] == head));
        let terminal = phase.last().unwrap();
        assert_eq!(terminal["exit_code"], 0);
        assert!(terminal["child_exit_ns"].is_u64());
    }
    eprint!("{report}");
}

/// Exercise the managed hook and native policy and Rust admissions without a remote service.
#[test]
#[ignore = "requires a local production plangraph binary via PLANGRAPH_TEST_CLI"]
fn managed_push_releases_the_shared_target_before_preflight() {
    let cli = Path::new(&env::var_os("PLANGRAPH_TEST_CLI").unwrap())
        .canonicalize()
        .unwrap();
    let fixture = Fixture::new();
    let checkout = fixture.clone("writer");
    let target = fixture.root.join("target");
    fs::create_dir(&target).unwrap();
    let mut installer = Command::new(env!("CARGO_BIN_EXE_commit-msg"));
    configure(&mut installer, &checkout);
    let installed = installer
        .arg("--install-managed")
        .arg(&checkout)
        .output()
        .unwrap();
    assert!(installed.status.success(), "{installed:?}");
    let lock = cargo_cache::lease_lock_path(&target).unwrap();
    let mut hasher = Command::new("sha256sum")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    hasher
        .stdin
        .take()
        .unwrap()
        .write_all(lock.as_os_str().as_encoded_bytes())
        .unwrap();
    let hash = hasher.wait_with_output().unwrap();
    assert!(hash.status.success());
    let hash = std::str::from_utf8(&hash.stdout)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    let remote = fixture.root.join("remote.git");
    let branch = "phase/batch-lease";
    let reference = "refs/heads/phase/batch-lease";
    for contended in [false, true] {
        let name = if contended { "contended" } else { "clean" };
        fixture.commit(&checkout, name, "ordinary content\n");
        let head = run(&checkout, &["rev-parse", "HEAD"]);
        let mut push = fixture.push_command(&checkout, branch);
        push.env(CLI, &cli).env_remove(CONTENDED);
        if contended {
            push.env(CONTENDED, "1");
        }
        assert_admissions(&push.output().unwrap(), contended, hash, &head);
        assert_eq!(run(&remote, &["rev-parse", reference]), head);
        assert!(cargo_cache::try_exclusive_lease(&target).unwrap().is_some());
    }
    let published = run(&remote, &["rev-parse", reference]);
    fixture.commit(&checkout, "bad-diff", "trailing whitespace \n");
    let refused = fixture
        .push_command(&checkout, branch)
        .env(CLI, &cli)
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success(), "{report}");
    assert!(
        report.contains("trailing whitespace") && report.contains("child_failed"),
        "{report}"
    );
    assert_eq!(run(&remote, &["rev-parse", reference]), published);
    assert!(cargo_cache::try_exclusive_lease(&target).unwrap().is_some());
    eprint!("{report}");
    eprintln!("{reference} remained at {published} after the Rust preflight refusal");

    fixture.commit(&checkout, "refused", &format!("{PRIVATE_WORD}\n"));
    let refused = fixture
        .push_command(&checkout, branch)
        .env(CLI, cli)
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success(), "{report}");
    assert!(
        report.contains("private-word") && !report.contains("lease_timeout"),
        "{report}"
    );
    assert_eq!(run(&remote, &["rev-parse", reference]), published);
    assert!(cargo_cache::try_exclusive_lease(&target).unwrap().is_some());
    eprint!("{report}");
    eprintln!("{reference} remained at {published} after the protected scrub refusal");
}
