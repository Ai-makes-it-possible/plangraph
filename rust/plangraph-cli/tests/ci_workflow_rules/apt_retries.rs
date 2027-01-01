//! Retry and deadline rules for host package installation.
use super::{jobs, step_named, steps, workflow};
use regex::Regex;
use serde_json::{json, Value};
#[cfg(unix)]
use std::process::Command;

/// Find apt invocations outside the bounded three-attempt loops, after resolving YAML aliases.
fn unbounded_apt_calls(wf: &Value) -> Vec<String> {
    let apt = Regex::new(r"\bapt-get\b").unwrap();
    let timed = Regex::new(
        r#"^if (?:! )?sudo (?:env DEBIAN_FRONTEND=noninteractive )?timeout -k (5s|15s) (60|120|"\$\{limits\[\$\(\(try - 1\)\)\]\}") apt-get (update|install)\b"#,
    )
    .unwrap();
    let mut gaps = Vec::new();
    for (id, job) in jobs(wf) {
        for step in steps(job) {
            let name = step["name"].as_str().unwrap_or_default();
            let chromium_install = name == "Install Chromium system dependencies";
            let (max_seconds, max_minutes) = if chromium_install {
                (960, 17)
            } else {
                (475, 8)
            };
            for (script, action_input) in [(&step["run"], false), (&step["with"]["command"], true)]
            {
                let script = script.as_str().unwrap_or_default();
                let outer_bound = action_input
                    && step["uses"] == "./.github/actions/bounded-step"
                    && step["with"]["seconds"].as_u64().is_some_and(|seconds| {
                        (1..=max_seconds).contains(&seconds)
                            && step["timeout-minutes"].as_u64().is_some_and(|minutes| {
                                (1..=max_minutes).contains(&minutes) && seconds + 1 < minutes * 60
                            })
                    });
                let mut retry_indent = None;
                let mut in_container = false;
                for line in script.lines() {
                    let code = line.trim();
                    let indent = line.len() - line.trim_start().len();
                    if id == "readme-clean" && code.ends_with("bash -s <<'CONTAINER'") {
                        in_container = true;
                    }
                    if code == "CONTAINER" {
                        in_container = false;
                    }
                    if retry_indent.is_some_and(|start| indent <= start) {
                        retry_indent = None;
                    }
                    if code == "for try in 1 2 3; do" {
                        retry_indent = Some(indent);
                    }
                    if in_container || code == r#"echo "apt-get install try $try failed""# {
                        continue;
                    }
                    if apt.is_match(code)
                        && !(outer_bound
                            && retry_indent.is_some()
                            && apt.find_iter(code).count() == 1
                            && timed.captures(code).is_some_and(|call| {
                                match (&call[2], &call[3]) {
                                    ("60", "update") | ("120", "install") => true,
                                    (_, "install") if chromium_install => script
                                        .lines()
                                        .any(|line| line.trim() == "limits=(400 200 200)"),
                                    _ => false,
                                }
                            }))
                    {
                        gaps.push(format!("{id} / {name}: {code}"));
                    }
                }
            }
        }
    }
    gaps
}

/// Check every host apt call and reject newly added calls even in an already bounded step.
#[test]
fn workflow_apt_calls_have_bounded_retries() {
    let mut wf = workflow();
    let gaps = unbounded_apt_calls(&wf);
    assert!(gaps.is_empty(), "unbounded apt calls: {gaps:#?}");

    let browser = wf["jobs"]["browser"]["steps"].as_array_mut().unwrap();
    let list = browser
        .iter()
        .position(|step| step["name"] == "List Chromium system dependencies")
        .unwrap();
    let script = browser[list]["with"]["command"].as_str().unwrap();
    for changed in [
        format!("{script}\nsudo apt-get install -y jq"),
        script.replace("1 2 3; do", "1; do"),
        script.replace("timeout -k 5s 60 ", ""),
    ] {
        wf["jobs"]["browser"]["steps"][list]["with"]["command"] = json!(changed);
        assert_eq!(unbounded_apt_calls(&wf).len(), 1);
    }
}

/// Each provisioning step shares the installer and runs before its matching setup step.
#[test]
fn host_package_steps_share_the_bounded_installer() {
    let wf = workflow();
    let jobs = jobs(&wf);
    let install = step_named(&jobs["rust-worker"], "Install protobuf compiler").unwrap();
    for (id, target) in [
        ("postgres-fixtures", "archive"),
        ("postgres-fixtures-build", "archive"),
        ("rust", "archive"),
        ("rust-test", "archive"),
        ("rust-worker", "protobuf"),
        ("rust-worker-guard", "protobuf"),
        ("rust-spike", "protobuf"),
        ("ui", "jail"),
    ] {
        let (name, next) = match target {
            "archive" => (
                "Install bubblewrap for the archive",
                "Set up Rust archive namespace",
            ),
            "jail" => ("Install bubblewrap for the jail", "Prepare the jail"),
            _ => ("Install protobuf compiler", ""),
        };
        let job_steps = steps(&jobs[id]);
        let at = job_steps
            .iter()
            .position(|step| step["name"] == name)
            .unwrap();
        let step = job_steps[at];
        assert_eq!(step["env"]["CI_APT_TARGET"], target, "{id}");
        assert_eq!(step["uses"], "./.github/actions/bounded-step", "{id}");
        assert_eq!(step["with"], install["with"], "{id}");
        assert!(step["continue-on-error"].is_null(), "{id}");
        assert_eq!(
            job_steps[at + 1]["name"]
                .as_str()
                .unwrap()
                .split(' ')
                .next(),
            Some("Save")
        );
        if next.is_empty() {
            assert!(step["if"].is_null(), "{id}");
        } else {
            assert_eq!(job_steps[at + 2]["name"], next, "{id}");
            assert_eq!(step["if"], job_steps[at + 2]["if"], "{id}");
        }
    }
}

/// Exercise the shared command with failing or timed-out apt calls and with installed prerequisites.
#[cfg(unix)]
#[test]
fn host_package_installer_retries_and_skips_installed_packages() {
    let wf = workflow();
    let step = step_named(&jobs(&wf)["rust-worker"], "Install protobuf compiler").unwrap();
    let script = step["with"]["command"].as_str().expect("shared installer");
    let stub = r#"
command() { [ "$HAVE_PROGRAM" = 1 ]; }
test() { [ "$HAVE_PROTO" = 1 ]; }
updates=0 installs=0
sudo() {
    case " $* " in
        *" apt-get update "*)
            echo update
            updates=$((updates + 1))
            if [ "$updates" -le "$FAIL_UPDATES" ]; then return 124; fi ;;
        *" apt-get install "*)
            echo install
            case "$CI_APT_TARGET:$*" in
                protobuf:*" protobuf-compiler libprotobuf-dev"|archive:*" bubblewrap"|jail:*" bubblewrap") ;;
                *) echo "unexpected package list: $*" >&2; exit 99 ;;
            esac
            installs=$((installs + 1))
            if [ "$installs" -le "$FAIL_INSTALLS" ]; then return 137; fi ;;
        *" dpkg --configure -a "*) echo repair ;;
        *) echo "unexpected command: $*" >&2; exit 99 ;;
    esac
}
"#;
    for (target, flags, want, success) in [
        ("protobuf", ["1", "1", "1", "3", "3"], "", true),
        ("archive", ["1", "0", "0", "3", "3"], "", true),
        ("jail", ["0", "1", "0", "3", "3"], "", true),
        (
            "protobuf",
            ["1", "1", "0", "1", "1"],
            "update repair update install repair install",
            true,
        ),
        (
            "archive",
            ["0", "0", "0", "0", "3"],
            "update install repair install repair install",
            false,
        ),
        (
            "jail",
            ["0", "0", "0", "3", "3"],
            "update repair update repair update",
            false,
        ),
        ("jail", ["0", "0", "0", "0", "0"], "update install", true),
    ] {
        let home = tempfile::tempdir().unwrap();
        let keys = [
            "CI_SELF_HOSTED_RUN",
            "HAVE_PROGRAM",
            "HAVE_PROTO",
            "FAIL_UPDATES",
            "FAIL_INSTALLS",
        ];
        let output = Command::new("bash")
            .args(["-euo", "pipefail", "-c", &format!("{stub}\n{script}")])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("CI_APT_TARGET", target)
            .env("HOME", home.path())
            .env("GITHUB_WORKSPACE", home.path())
            .env("RUNNER_TEMP", home.path())
            .envs(keys.into_iter().zip(flags))
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(i32::from(!success)),
            "{output:?}"
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        let calls: Vec<_> = stdout
            .lines()
            .filter(|line| matches!(*line, "update" | "install" | "repair"))
            .collect();
        assert_eq!(calls.join(" "), want, "{target}: {flags:?}\n{stdout}");
    }
}

#[path = "apt_cache.rs"]
pub(crate) mod apt_cache;
#[path = "cache_warm.rs"]
mod cache_warm;
#[path = "fixture_cache.rs"]
mod fixture_cache;
