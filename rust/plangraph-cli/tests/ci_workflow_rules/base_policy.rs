//! Replay the base policy binary's publisher, fetch and hand-over from the real workflow steps.
use super::bindings::{commit, expand, git, job_outputs, needs_outputs, runner, step_env};
use super::bindings::{step_outputs, write};
use super::{json, root, step_named, workflow, Command, Value};
use pg_worker_core::ci_base_policy::{
    ARCHIVE, DIGEST, MAIN_ARTIFACT, PUBLISHER, RUN_ARTIFACT, WORKFLOW,
};
use pg_worker_core::executable_test_support::{write_executable, write_ready_script};
use std::fs;
use std::path::{Path, PathBuf};

#[path = "base_policy_wiring.rs"]
mod wiring;

const HELPER: &str = "rust/worker-core/src/ci_base_policy.rs";
/// A candidate fetcher that accepts anything; only the base commit's may ever run.
const FORGED: &str =
    "fn main() { std::fs::write(std::env::args().nth(1).unwrap(), \"forged\").unwrap(); }\n";
/// Answers only the fetcher's own queries; anything else fails as GitHub would not serve it.
const GH: &str = r#"#!/bin/sh
[ -n "${FIXTURE:-}" ] || exit 0
echo "$*" >> "$FIXTURE/calls"
case "$1 $2" in
  "api repos/owner/name/actions/workflows/tests.yml/runs?event=push&branch=main&head_sha=$BASE_SHA&per_page=20") file=runs ;;
  "api repos/owner/name/actions/runs/5/jobs?filter=latest&per_page=100") file=jobs ;;
  "run download") [ "$4 $5" = "--repo owner/name" ] && [ -d "$FIXTURE/artifacts/$3/$7" ] || exit 1
    mkdir -p "$9"; exec cp "$FIXTURE/artifacts/$3/$7"/* "$9"/ ;;
  *) exit 1 ;;
esac
exec jq -r "$4" "$FIXTURE/$file.json"
"#;
/// "Compiles" a runnable binary that names the source tree it was built in.
const CARGO: &str = r#"#!/bin/sh
[ -n "${FIXTURE:-}" ] || exit 0
printf '%s|token=%s\n' "$*" "${GH_TOKEN-unset}" >> "$FIXTURE/cargo"
target=rust/target
while [ $# -gt 0 ]; do case "$1" in --target-dir) target=$2 ;; --bin) bin=$2 ;; esac; shift; done
mkdir -p "$target/debug"; objcopy --add-section .fixture=rust/source-commit /bin/true "$target/debug/$bin"
"#;
const SOURCE: &str = "rust/source-commit";
const BASE_SOURCE: &str = "built-from-base";

struct Fixture {
    dir: tempfile::TempDir,
    bare: String,
    base: String,
    head: String,
}

struct Outcome {
    log: String,
    cargo: String,
    calls: String,
    policy: PathBuf,
    outputs: String,
}

impl Outcome {
    /// The fetched binary runs and nothing was compiled.
    fn assert_fetched(&self, bytes: &[u8]) {
        assert_eq!(self.cargo, "", "{}", self.log);
        assert!(self.policy.ends_with("plangraph"), "{}", self.log);
        assert_eq!(fs::read(&self.policy).unwrap(), bytes);
        let run = pg_worker_core::executable_test_support::spawn(&mut Command::new(&self.policy))
            .and_then(|mut child| child.wait())
            .unwrap();
        assert!(run.success(), "{}", self.log);
    }

    /// The fetch was refused with a warning and the base policy was compiled without the token.
    fn assert_compiled(&self, case: &str) {
        assert!(self.log.contains("::warning"), "{case}: {}", self.log);
        assert!(
            self.cargo.contains("-p plangraph-cli") && self.cargo.contains("token=unset"),
            "{case}: {:?} {}",
            self.cargo,
            self.log
        );
        assert!(built_from_base(&fs::read(&self.policy).unwrap()), "{case}");
    }
}

fn built_from_base(binary: &[u8]) -> bool {
    binary
        .windows(BASE_SOURCE.len())
        .any(|part| part == BASE_SOURCE.as_bytes())
}

/// Run a script with only the toolchain's variables and the fixture's commands.
fn bash(cwd: &Path, bin: &Path, script: &str, env: &[(&str, &str)]) -> std::process::Output {
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let mut command = Command::new("bash");
    command
        .args(["-c", script])
        .current_dir(cwd)
        .env_clear()
        .env("PATH", path);
    for name in ["HOME", "CARGO_HOME", "RUSTUP_HOME", "RUSTUP_TOOLCHAIN"] {
        if let Ok(value) = std::env::var(name) {
            command.env(name, value);
        }
    }
    command.envs(env.iter().copied()).output().unwrap()
}

fn step_script(job: &str, name: &str) -> String {
    let workflow = workflow();
    let step = step_named(&workflow["jobs"][job], name).unwrap_or_else(|| panic!("{job}: {name}"));
    step["run"].as_str().unwrap().to_owned()
}

impl Fixture {
    /// A base commit that owns the fetcher and a candidate that replaces it.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        let selector = "rust/plangraph-cli/src/ci_select/mod.rs";
        let bare = commit(&repo, &[(selector, "//\n"), (SOURCE, "built-from-bare")]);
        let helper = fs::read_to_string(root().join(HELPER)).unwrap();
        let base = commit(&repo, &[(HELPER, &helper), (SOURCE, BASE_SOURCE)]);
        let head = commit(&repo, &[(HELPER, FORGED), (SOURCE, "built-from-head")]);
        let bin = dir.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        write_ready_script(&bin, "gh", GH);
        write_ready_script(&bin, "cargo", CARGO);
        Self {
            dir,
            bare,
            base,
            head,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn artifact(&self, run: u32, name: &str) -> PathBuf {
        self.path(&format!("artifacts/{run}/{name}"))
    }

    fn run_record(&self) -> Value {
        json!({"id": 5, "repository": {"id": 77}, "head_repository": {"id": 77}, "path": WORKFLOW,
            "event": "push", "head_branch": "main", "head_sha": self.base, "status": "in_progress"})
    }

    fn api(&self, run: &Value, job: &str, conclusion: Value) {
        write(
            &self.path("runs.json"),
            json!({"workflow_runs": [run]}).to_string(),
        );
        let jobs = json!({"jobs": [{"name": job, "conclusion": conclusion}]});
        write(&self.path("jobs.json"), jobs.to_string());
    }

    /// Produce push run 5's artifact with the publisher job's own build script.
    fn publish(&self) -> Vec<u8> {
        let temp = self.path("publisher");
        fs::create_dir_all(&temp).unwrap();
        let fixture = self.dir.path().to_str().unwrap();
        // The push run that publishes has the base commit checked out.
        git(&self.path("repo"), &["checkout", "-q", &self.base]);
        let out = bash(
            &self.path("repo"),
            &self.path("bin"),
            &step_script("base-policy", "Build the CI policy binary of this commit"),
            &[
                ("RUNNER_TEMP", temp.to_str().unwrap()),
                ("FIXTURE", fixture),
            ],
        );
        assert!(out.status.success(), "{out:?}");
        git(&self.path("repo"), &["checkout", "-q", &self.head]);
        fs::remove_file(self.path("cargo")).unwrap();
        let artifact = self.artifact(5, MAIN_ARTIFACT);
        fs::create_dir_all(artifact.parent().unwrap()).unwrap();
        fs::rename(temp.join(MAIN_ARTIFACT), &artifact).unwrap();
        self.api(&self.run_record(), PUBLISHER, json!("success"));
        let published = member(&artifact.join(ARCHIVE));
        assert!(built_from_base(&published));
        published
    }

    /// Replay one job's policy step for the given base.
    fn step(&self, job: &str, base: &str, handed: &str) -> Outcome {
        let temp = tempfile::Builder::new()
            .tempdir_in(self.dir.path())
            .unwrap()
            .keep();
        let repo = self.path("repo");
        for log in ["cargo", "calls"] {
            let _ = fs::remove_file(self.path(log));
        }
        let (env_file, output_file) = (temp.join("env"), temp.join("output"));
        // select's digest reaches ci-gate only through the job's output mapping.
        let recorded = job_outputs("select", &step_outputs("base-policy", [("sha256", handed)]));
        let mut context = needs_outputs("select", &recorded);
        context.extend(runner(base, &temp));
        let mut bound = step_env(job, "Build the base CI policy", &context);
        for (name, value) in [
            ("GITHUB_REPOSITORY", "owner/name"),
            ("GITHUB_REPOSITORY_ID", "77"),
            ("GITHUB_RUN_ID", "900"),
            ("RUNNER_TEMP", temp.to_str().unwrap()),
            ("GITHUB_ENV", env_file.to_str().unwrap()),
            ("GITHUB_OUTPUT", output_file.to_str().unwrap()),
            ("FIXTURE", self.dir.path().to_str().unwrap()),
        ] {
            bound.insert(name.into(), value.into());
        }
        let env: Vec<_> = bound
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        let script = step_script(job, "Build the base CI policy");
        let out = bash(&repo, &self.path("bin"), &script, &env);
        assert!(out.status.success(), "{out:?}");
        let exported = fs::read_to_string(env_file).unwrap();
        let policy = exported.trim().strip_prefix("CI_BASE_POLICY=").unwrap();
        Outcome {
            log: String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr),
            cargo: fs::read_to_string(self.path("cargo")).unwrap_or_default(),
            calls: fs::read_to_string(self.path("calls")).unwrap_or_default(),
            policy: policy.into(),
            outputs: fs::read_to_string(output_file).unwrap_or_default(),
        }
    }
}

/// The binary inside a policy archive.
fn member(archive: &Path) -> Vec<u8> {
    let out = Command::new("tar")
        .arg("-xOf")
        .arg(archive)
        .arg("plangraph")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    out.stdout
}

/// Replace the run's archive by one holding a script that prints nothing but succeeds.
fn hand_over(into: &Path, body: &str) {
    let staging = tempfile::tempdir().unwrap();
    write_executable(staging.path().join("plangraph"), body);
    fs::create_dir_all(into).unwrap();
    let status = Command::new("tar")
        .arg("-cf")
        .arg(into.join(ARCHIVE))
        .arg("-C")
        .arg(staging.path())
        .arg("plangraph")
        .status()
        .unwrap();
    assert!(status.success());
}

fn sha256(path: &Path) -> String {
    let out = Command::new("sha256sum").arg(path).output().unwrap();
    String::from_utf8(out.stdout).unwrap()[..64].to_owned()
}

/// The upload step and the job output the workflow declares carry the archive and its digest.
fn assert_handed_over(written: &str, binary: &[u8]) {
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

/// Both jobs take what a still running push of the base published, and select records its digest.
#[test]
fn published_binary_of_a_running_main_push_is_used_without_a_build() {
    let fixture = Fixture::new();
    let bytes = fixture.publish();
    for job in ["select", "ci-gate"] {
        let outcome = fixture.step(job, &fixture.base, "");
        outcome.assert_fetched(&bytes);
        if job == "select" {
            assert_handed_over(&outcome.outputs, &bytes);
        } else {
            assert_eq!(outcome.outputs, "");
        }
    }
    let mut suffixed = fixture.run_record();
    suffixed["path"] = json!(format!("{WORKFLOW}@main"));
    fixture.api(&suffixed, PUBLISHER, json!("success"));
    fixture
        .step("select", &fixture.base, "")
        .assert_fetched(&bytes);
}

/// Each provenance, publisher and digest refusal falls back to the build.
#[test]
fn every_refused_published_binary_is_compiled_with_a_warning() {
    let fixture = Fixture::new();
    fixture.publish();
    let artifact = fixture.artifact(5, MAIN_ARTIFACT);
    for (case, field, value) in [
        ("repository id", "/repository/id", json!(78)),
        ("head repository id", "/head_repository/id", json!(78)),
        (
            "workflow path",
            "/path",
            json!(".github/workflows/other.yml"),
        ),
        ("pull request event", "/event", json!("pull_request")),
        ("branch", "/head_branch", json!("feature")),
        ("head sha", "/head_sha", json!(fixture.bare)),
    ] {
        let mut run = fixture.run_record();
        *run.pointer_mut(field).unwrap() = value;
        fixture.api(&run, PUBLISHER, json!("success"));
        fixture
            .step("select", &fixture.base, "")
            .assert_compiled(case);
    }
    for (case, job, conclusion) in [
        ("publisher running", PUBLISHER, Value::Null),
        ("publisher failed", PUBLISHER, json!("failure")),
        ("publisher absent", "ci-gate", json!("success")),
    ] {
        fixture.api(&fixture.run_record(), job, conclusion);
        fixture
            .step("select", &fixture.base, "")
            .assert_compiled(case);
    }
    fixture.api(&fixture.run_record(), PUBLISHER, json!("success"));
    let digest = artifact.join(DIGEST);
    let published = fs::read(&digest).unwrap();
    for (case, text) in [("wrong digest", "0".repeat(64)), ("no digest", "".into())] {
        fs::write(&digest, text).unwrap();
        fixture
            .step("ci-gate", &fixture.base, "")
            .assert_compiled(case);
    }
    fs::remove_file(&digest).unwrap();
    fixture
        .step("select", &fixture.base, "")
        .assert_compiled("digest file missing");
    fs::write(&digest, published).unwrap();
    hand_over(&artifact, "#!/bin/sh\n: altered\n");
    fixture
        .step("select", &fixture.base, "")
        .assert_compiled("altered binary");
    fs::remove_dir_all(artifact).unwrap();
    fixture
        .step("select", &fixture.base, "")
        .assert_compiled("artifact missing");
}

/// ci-gate accepts the run artifact only under the digest in the select job's output.
#[test]
fn gate_takes_only_the_binary_select_recorded() {
    let fixture = Fixture::new();
    let published = fixture.publish();
    let handed = fixture.artifact(900, RUN_ARTIFACT);
    let own = "#!/bin/sh\n: handed over\n";
    hand_over(&handed, own);
    let digest = sha256(&handed.join(ARCHIVE));
    let outcome = fixture.step("ci-gate", &fixture.base, &digest);
    outcome.assert_fetched(own.as_bytes());
    assert!(!outcome.calls.contains("api "), "{}", outcome.calls);

    // A digest beside the file does not count, and the published binary is no substitute.
    hand_over(&handed, "#!/bin/sh\n: replaced\n");
    write(&handed.join(DIGEST), sha256(&handed.join(ARCHIVE)));
    fixture
        .step("ci-gate", &fixture.base, &digest)
        .assert_compiled("wrong run digest");
    fixture
        .step("ci-gate", &fixture.base, "not-a-digest")
        .assert_compiled("malformed run digest");
    fs::remove_dir_all(handed).unwrap();
    fixture
        .step("ci-gate", &fixture.base, &digest)
        .assert_compiled("run artifact missing");
    // Select handed nothing over, as on the text-only route: the published binary serves.
    fixture
        .step("ci-gate", &fixture.base, "")
        .assert_fetched(&published);
}

/// The fetcher is the base commit's: a base without one compiles and asks GitHub nothing.
#[test]
fn a_base_without_the_fetcher_compiles_and_never_runs_the_candidates() {
    let fixture = Fixture::new();
    fixture.publish();
    let outcome = fixture.step("select", &fixture.bare, "");
    assert_eq!(outcome.calls, "");
    assert!(outcome.cargo.contains("--target-dir"), "{}", outcome.cargo);
    let compiled = fs::read(outcome.policy).unwrap();
    assert!(!built_from_base(&compiled) && compiled.len() > "forged".len());
}
