//! The shared target folder of the two builds in select, and the workflow wiring around them.
use super::super::{step_named, steps, workflow, Command};
use super::{bash, commit, git, step_script};
use pg_worker_core::ci_base_policy::{MAIN_ARTIFACT, PUBLISHER, RUN_ARTIFACT};
use std::fs;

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
        ],
    );
    commit(&repo, &[(main, "fn main() { print!(\"head\"); }\n")]);
    let target = repo.join("rust/target");
    let (env_file, output_file) = (temp.join("env"), temp.join("output"));
    let script = step_script("select", "Build the base CI policy")
        + "\ncargo run --quiet --locked --manifest-path rust/Cargo.toml -p plangraph-cli --bin plangraph";
    // The host's cargo wrapper would queue a second build inside this one.
    std::os::unix::fs::symlink(env!("CARGO"), dir.path().join("cargo")).unwrap();
    let out = bash(
        &repo,
        dir.path(),
        &script,
        &[
            ("BASE_SHA", &base),
            ("SHARED_TARGET_DIR", target.to_str().unwrap()),
            ("RUNNER_TEMP", temp.to_str().unwrap()),
            ("GITHUB_ENV", env_file.to_str().unwrap()),
            ("GITHUB_OUTPUT", output_file.to_str().unwrap()),
        ],
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "head", "{out:?}");
    let exported = fs::read_to_string(env_file).unwrap();
    let handed = exported.trim().strip_prefix("CI_BASE_POLICY=").unwrap();
    assert_eq!(Command::new(handed).output().unwrap().stdout, b"base");
}

/// Only a push to main publishes, the digest is select's output, and the upload precedes head code.
#[test]
fn the_workflow_wires_the_publisher_and_the_hand_over() {
    let workflow = workflow();
    let jobs = &workflow["jobs"];
    let publisher = &jobs["base-policy"];
    assert_eq!(publisher["name"], PUBLISHER);
    for step in steps(publisher) {
        assert_eq!(
            step["if"],
            "github.event_name == 'push' && github.ref == 'refs/heads/main'"
        );
        assert!(!step["uses"]
            .as_str()
            .unwrap_or("")
            .starts_with("actions/cache"));
    }
    assert_eq!(
        steps(publisher).last().unwrap()["with"]["name"],
        MAIN_ARTIFACT
    );
    let select = steps(&jobs["select"]);
    let at = |name: &str| select.iter().position(|step| step["name"] == name).unwrap();
    let upload = at("Hand the base CI policy to ci-gate");
    assert_eq!(upload, at("Build the base CI policy") + 1);
    assert!(upload < at("Select test suites"));
    assert_eq!(select[upload]["with"]["name"], RUN_ARTIFACT);
    assert_eq!(select[upload]["continue-on-error"], true);
    assert_eq!(
        select[upload]["with"]["path"],
        "${{ steps.base-policy.outputs.path }}"
    );
    assert_eq!(
        jobs["select"]["outputs"]["base-policy-sha256"],
        "${{ steps.base-policy.outputs.sha256 }}"
    );
    let gate = &jobs["ci-gate"];
    assert_eq!(gate["permissions"]["actions"], "read");
    let fetch = step_named(gate, "Build the base CI policy").unwrap();
    assert_eq!(
        fetch["env"]["RUN_POLICY_SHA256"],
        "${{ needs.select.outputs.base-policy-sha256 }}"
    );
    for step in [fetch, select[at("Build the base CI policy")]] {
        assert_eq!(step["env"]["GH_TOKEN"], "${{ github.token }}");
    }
}
