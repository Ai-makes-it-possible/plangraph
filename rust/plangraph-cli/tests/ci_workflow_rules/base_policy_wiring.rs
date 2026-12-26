//! The shared target folder of the two builds in select, and the workflow wiring around them.
use super::super::bindings::{
    commit, env_of, expand, git, job_outputs, runner, step_outputs, Context,
};
use super::super::{step_named, steps, workflow, Command, Value};
use super::{bash, member, sha256};
use pg_worker_core::ci_base_policy::{
    ARCHIVE, BUILD_STEP, HANDED_OVER, HAND_OVER_STEP, MAIN_ARTIFACT, PUBLISHER, RUN_ARTIFACT,
    SELECT_JOB,
};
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

const BUILD: &str = "Build the base CI policy";
const SELECT: &str = "Select test suites";

/// What select's two build steps left behind over a base and a head that pin different toolchains.
struct Replay {
    dir: tempfile::TempDir,
    out: std::process::Output,
    shared: String,
    exported: String,
}

/// What a merge-group run fills into the expressions of the selection step.
fn merge_group(base: &str, head: &str, temp: &Path) -> Context {
    let mut context = runner(base, temp);
    let reuse = "github.event_name == 'pull_request' && github.event.pull_request.base.ref == github.event.repository.default_branch && github.event.pull_request.head.repo.id == github.event.repository.id";
    for (name, value) in [
        (reuse, "false"),
        ("github.event_name == 'workflow_dispatch' && github.ref == 'refs/heads/main' && inputs.full", "false"),
        (
            "github.event.pull_request.head.sha || github.event.merge_group.head_sha || github.sha",
            head,
        ),
        (
            "github.event.pull_request.head.ref || github.ref_name",
            "gh-readonly-queue/main/pr-1",
        ),
        ("toJSON(github.event.pull_request.labels.*.name)", "[]"),
        ("github.event.pull_request.base.ref", ""),
        ("github.event.pull_request.number", ""),
        ("github.event.action", "checks_requested"),
        ("vars.LAND_CREATOR_ID", ""),
        ("vars.CI_FULL_DISPATCH_ACTOR_ID", ""),
        ("github.event_name", "merge_group"),
        ("github.repository", "owner/name"),
        ("github.sha", head),
    ] {
        context.insert(name.into(), value.into());
    }
    context
}

/// Run select's build steps as `workflow` writes them, each with its own env; a failed step ends the run.
fn replay(workflow: &Value) -> Replay {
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
    let head = commit(
        &repo,
        &[
            (main, "fn main() { print!(\"head\"); }\n"),
            (
                "rust-toolchain.toml",
                "[toolchain]\nchannel = \"head-pin\"\n",
            ),
        ],
    );
    // The toolchain's own cargo: the host's cargo wrapper would queue a second build inside this one.
    write_ready_script(dir.path(), "cargo", PINNED_CARGO);
    let pins = dir.path().join("pins");
    let rustc = Path::new(env!("CARGO")).with_file_name("rustc");
    let env_file = temp.join("env");
    let context = merge_group(&base, &head, &temp);
    let mut shared = String::new();
    let mut last = None;
    for name in [BUILD, SELECT] {
        // What an earlier step wrote to GITHUB_ENV, under the step's own env.
        let written = fs::read_to_string(&env_file).unwrap_or_default();
        let mut bound: Context = written
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(name, value)| (name.into(), value.into()))
            .collect();
        bound.extend(env_of(workflow, "select", name, &context));
        if name == BUILD {
            shared = bound["SHARED_TARGET_DIR"].clone();
        }
        // The variable this test runs under would hide which directory each build starts in.
        bound.entry("RUSTUP_TOOLCHAIN".into()).or_default();
        let output_file = temp.join("output");
        for (name, value) in [
            ("PINS", pins.to_str().unwrap()),
            ("REAL_CARGO", env!("CARGO")),
            ("REAL_RUSTC", rustc.to_str().unwrap()),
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
        let step = step_named(&workflow["jobs"]["select"], name).unwrap();
        let script = expand(step["run"].as_str().unwrap(), &context);
        let out = bash(&repo, dir.path(), &script, &env);
        let failed = !out.status.success();
        last = Some(out);
        if failed {
            break;
        }
    }
    let exported = fs::read_to_string(env_file).unwrap_or_default();
    Replay {
        dir,
        out: last.unwrap(),
        shared,
        exported,
    }
}

/// Real Cargo: the head build in the shared folder must not take the base's crates as fresh.
#[test]
fn the_head_build_after_the_shared_base_build_compiles_the_head() {
    let run = replay(&workflow());
    let out = &run.out;
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "head", "{out:?}");
    let pins = fs::read_to_string(run.dir.path().join("pins")).unwrap();
    assert_eq!(pins, "base-pin\nhead-pin\n");
    // With the base binary handed to the selection step, it asks for no Windows legs.
    let outputs = fs::read_to_string(run.dir.path().join("temp/output")).unwrap();
    assert!(!outputs.contains("windows-required"), "{outputs}");
    let handed = run.exported.trim().strip_prefix("CI_BASE_POLICY=").unwrap();
    assert_eq!(Command::new(handed).output().unwrap().stdout, b"base");
    // Both builds used one folder, which now holds the head's binary.
    assert!(Path::new(&run.shared).starts_with(run.dir.path().join("temp")));
    let shared = Path::new(&run.shared).join("debug/plangraph");
    assert_eq!(Command::new(shared).output().unwrap().stdout, b"head");
}

/// A compiler chosen by hand in either build step fails the replay at the shim.
#[test]
fn the_replay_rejects_a_compiler_chosen_by_hand() {
    for name in [BUILD, SELECT] {
        for by_argument in [false, true] {
            let mut copy = workflow();
            let steps = copy["jobs"]["select"]["steps"].as_array_mut().unwrap();
            let step = steps.iter_mut().find(|step| step["name"] == name).unwrap();
            if by_argument {
                let run = step["run"].as_str().unwrap();
                let changed = run
                    .replace("cargo build ", "cargo +nightly build ")
                    .replace("cargo run ", "cargo +nightly run ");
                assert_ne!(changed, run, "{name}");
                step["run"] = changed.into();
            } else {
                step["env"]["RUSTC"] = "/usr/bin/other-rustc".into();
            }
            let out = replay(&copy).out;
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(!out.status.success(), "{name}: {out:?}");
            assert!(
                stderr.contains("cargo shim: the workflow chose a compiler by hand"),
                "{name} {by_argument}: {stderr}"
            );
        }
    }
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

/// The fetcher names the real job and steps, and nothing of a run starts beside its hand-over.
#[test]
fn the_workflow_uploads_the_hand_over_before_any_job_of_the_change_starts() {
    let workflow = workflow();
    let jobs = workflow["jobs"].as_object().unwrap();
    assert_eq!(jobs["select"]["name"], SELECT_JOB);
    assert!(step_named(&jobs["select"], BUILD_STEP).is_some());
    let names: Vec<_> = steps(&jobs["select"])
        .iter()
        .map(|step| step["name"].as_str().unwrap_or_default().to_owned())
        .collect();
    let at = names
        .iter()
        .position(|name| name == HAND_OVER_STEP)
        .unwrap();
    assert_eq!(names[at - 1], BUILD_STEP);
    // The next step only reports, in its name, what the upload step itself put out.
    let select = steps(&jobs["select"]);
    assert_eq!(select[at]["id"], "hand-over");
    assert_eq!(
        select[at + 1]["name"],
        format!("{HANDED_OVER}${{{{ steps.hand-over.outputs.artifact-id }}}} sha256 ${{{{ steps.hand-over.outputs.artifact-digest }}}}")
    );
    assert_eq!(
        select[at + 1]["if"],
        "steps.hand-over.outputs.artifact-id != ''"
    );
    assert_eq!(select[at + 1]["run"], "true");
    for (name, job) in jobs {
        let needs = &job["needs"];
        let waits = needs == "select"
            || needs
                .as_array()
                .is_some_and(|needs| needs.iter().any(|need| need == "select"));
        assert!(
            name == "select" || waits,
            "{name} may run beside the hand-over"
        );
    }
    assert!(Command::new("unzip")
        .arg("-v")
        .output()
        .unwrap()
        .status
        .success());
}
