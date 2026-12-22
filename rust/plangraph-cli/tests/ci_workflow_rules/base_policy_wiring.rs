//! The shared target folder of the two builds in select, and the workflow wiring around them.
use super::super::bindings::{commit, expand, git, job_outputs, runner, step_env, step_outputs};
use super::super::{step_named, steps, workflow, Command};
use super::{bash, member, sha256, step_script};
use pg_worker_core::ci_base_policy::{ARCHIVE, MAIN_ARTIFACT, PUBLISHER, RUN_ARTIFACT};
use pg_worker_core::executable_test_support::write_ready_script;
use std::fs;
use std::path::{Path, PathBuf};

/// Records the pin of the directory cargo starts in, refuses a compiler chosen by hand and runs the real cargo.
const PINNED_CARGO: &str = r#"#!/bin/sh
[ -n "${PINS:-}" ] || exit 0
chosen="${RUSTC-}${CARGO_BUILD_RUSTC-}${RUSTUP_TOOLCHAIN-}"
case "${1-}" in +*) chosen=$1 ;; esac
[ -z "$chosen" ] || { echo "cargo shim: the workflow chose a compiler by hand: $chosen" >&2; exit 1; }
pin=$(sed -n 's/^channel = "\(.*\)"$/\1/p' rust-toolchain.toml 2>/dev/null)
echo "${pin:-runner-default}" >> "$PINS"
RUSTC="$REAL_RUSTC" exec "$REAL_CARGO" "$@"
"#;

/// The upload step and the job output the workflow declares carry the archive and its digest.
pub(super) fn assert_handed_over(written: &str, binary: &[u8]) {
    let written = written.lines().map(|line| line.split_once('=').unwrap());
    let steps = step_outputs("base-policy", written);
    let workflow = workflow();
    let upload = step_named(
        &workflow["jobs"]["select"],
        "Hand the base CI policy to ci-gate",
    );
    let archive = PathBuf::from(expand(
        upload.unwrap()["with"]["path"].as_str().unwrap(),
        &steps,
    ));
    assert!(archive.ends_with(ARCHIVE), "{archive:?}");
    assert_eq!(member(&archive), binary);
    assert_eq!(
        job_outputs("select", &steps)["base-policy-sha256"],
        sha256(&archive)
    );
}

/// Real Cargo: the head build in the shared folder must not take the base's crates as fresh.
#[test]
fn the_head_build_after_the_shared_base_build_compiles_the_head() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let temp = dir.path().join("temp");
    for path in [&repo, &temp] {
        fs::create_dir_all(path).unwrap();
    }
    git(&repo, &["init", "-q"]);
    let main = "rust/plangraph-cli/src/main.rs";
    let base = commit(
        &repo,
        &[
            (".gitignore", "target\n"),
            ("rust/Cargo.toml", "[workspace]\nmembers = [\"plangraph-cli\"]\nresolver = \"2\"\n"),
            ("rust/Cargo.lock", "version = 3\n\n[[package]]\nname = \"plangraph-cli\"\nversion = \"0.1.0\"\n"),
            ("rust/plangraph-cli/Cargo.toml", "[package]\nname = \"plangraph-cli\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[[bin]]\nname = \"plangraph\"\npath = \"src/main.rs\"\n"),
            ("rust/plangraph-cli/src/ci_select/mod.rs", "//\n"),
            (main, "fn main() { print!(\"base\"); }\n"),
            ("rust-toolchain.toml", "[toolchain]\nchannel = \"base-pin\"\n"),
        ],
    );
    commit(
        &repo,
        &[
            (main, "fn main() { print!(\"head\"); }\n"),
            (
                "rust-toolchain.toml",
                "[toolchain]\nchannel = \"head-pin\"\n",
            ),
        ],
    );
    let context = runner(&base, &temp);
    let mut bound = step_env("select", "Build the base CI policy", &context);
    let shared = bound["SHARED_TARGET_DIR"].clone();
    assert!(Path::new(&shared).starts_with(&temp), "{shared}");
    let workflow = workflow();
    let selection = step_named(&workflow["jobs"]["select"], "Select test suites").unwrap();
    let head_target = expand(
        selection["env"]["CARGO_TARGET_DIR"].as_str().unwrap(),
        &context,
    );
    let (env_file, output_file) = (temp.join("env"), temp.join("output"));
    let script = step_script("select", "Build the base CI policy")
        + "\nCARGO_TARGET_DIR=$HEAD_TARGET cargo run --quiet --locked --manifest-path rust/Cargo.toml -p plangraph-cli --bin plangraph";
    // The toolchain's own cargo: the host's cargo wrapper would queue a second build inside this one.
    write_ready_script(dir.path(), "cargo", PINNED_CARGO);
    let pins = temp.join("pins");
    let rustc = Path::new(env!("CARGO")).with_file_name("rustc");
    // The variable this test runs under would hide which directory each build starts in.
    bound.entry("RUSTUP_TOOLCHAIN".into()).or_default();
    for (name, value) in [
        ("PINS", pins.to_str().unwrap()),
        ("REAL_CARGO", env!("CARGO")),
        ("REAL_RUSTC", rustc.to_str().unwrap()),
        ("HEAD_TARGET", head_target.as_str()),
        ("RUNNER_TEMP", temp.to_str().unwrap()),
        ("GITHUB_ENV", env_file.to_str().unwrap()),
        ("GITHUB_OUTPUT", output_file.to_str().unwrap()),
    ] {
        bound.insert(name.into(), value.into());
    }
    let env: Vec<_> = bound
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let out = bash(&repo, dir.path(), &script, &env);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "head", "{out:?}");
    assert_eq!(fs::read_to_string(&pins).unwrap(), "base-pin\nhead-pin\n");
    let exported = fs::read_to_string(env_file).unwrap();
    let handed = exported.trim().strip_prefix("CI_BASE_POLICY=").unwrap();
    assert_eq!(Command::new(handed).output().unwrap().stdout, b"base");
    // Both builds used one folder, which now holds the head's binary.
    let shared = Path::new(&shared).join("debug/plangraph");
    assert_eq!(Command::new(shared).output().unwrap().stdout, b"head");
}

/// Only a push to main publishes, outside the gate, and no candidate step precedes the verdict's binary.
#[test]
fn the_workflow_wires_the_publisher_and_the_hand_over() {
    let workflow = workflow();
    let jobs = &workflow["jobs"];
    let publisher = &jobs["base-policy"];
    assert_eq!(publisher["name"], PUBLISHER);
    assert_eq!(
        publisher["if"],
        "${{ !cancelled() && needs.select.result != 'skipped' && github.event_name == 'push' && github.ref == 'refs/heads/main' }}"
    );
    assert_eq!(publisher["continue-on-error"], true);
    for step in steps(publisher) {
        let uses = step["uses"].as_str().unwrap_or("");
        assert!(!uses.starts_with("actions/cache"));
    }
    let notice = steps(publisher).pop().unwrap();
    assert_eq!(notice["if"], "failure()");
    assert!(notice["run"].as_str().unwrap().contains("::notice"));
    let upload = steps(publisher)
        .into_iter()
        .find(|step| step["with"]["name"] == MAIN_ARTIFACT);
    assert!(upload.is_some());

    let gate = &jobs["ci-gate"];
    let needs = gate["needs"].as_array().unwrap();
    assert!(needs.iter().all(|job| job != "base-policy"));
    assert_eq!(gate["permissions"]["actions"], "read");
    let candidate = |step: &&super::super::Value| {
        step["uses"]
            .as_str()
            .is_some_and(|uses| uses.starts_with("./"))
    };
    let select = steps(&jobs["select"]);
    let at = |name: &str| select.iter().position(|step| step["name"] == name).unwrap();
    let upload = at("Hand the base CI policy to ci-gate");
    assert_eq!(upload, at("Build the base CI policy") + 1);
    assert!(upload < at("Select test suites"));
    assert!(select.iter().position(candidate).unwrap() > upload);
    assert_eq!(select[upload]["with"]["name"], RUN_ARTIFACT);
    assert_eq!(select[upload]["continue-on-error"], true);
    let gate = steps(gate);
    let verdict = gate.iter().position(|step| step["name"] == "Gate").unwrap();
    assert!(gate.iter().position(candidate).unwrap() > verdict);
}
