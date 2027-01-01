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
            "install repair update repair update install",
            true,
        ),
        (
            "archive",
            ["0", "0", "0", "0", "3"],
            "install repair update install repair install",
            false,
        ),
        (
            "jail",
            ["0", "0", "0", "3", "3"],
            "install repair update repair update",
            false,
        ),
        ("jail", ["0", "0", "0", "3", "0"], "install", true),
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

/// The only cache steps the guards over cache steps let through besides the build cache: the restore and the
/// save of the apt package files of one kind, by exact name, action, path, key and condition.
pub(crate) fn is_apt_package_cache(step: &Value) -> bool {
    let Some(object) = step.as_object() else {
        return false;
    };
    let name = step["name"].as_str().unwrap_or_default();
    ["bubblewrap", "protobuf"].into_iter().any(|kind| {
        let with = json!({
            "path": format!("~/apt-archives/{kind}"),
            "key": format!("apt-{kind}-{CACHE_KEY}"),
        });
        let (action, word, gate) = match name.split(' ').next() {
            Some("Restore") => ("actions/cache/restore@v4", "Restore", None),
            Some("Save") => (
                "actions/cache/save@v4",
                "Save",
                Some(format!(
                    "github.ref == 'refs/heads/main' && steps.apt-{kind}.outputs.cache-hit != 'true'"
                )),
            ),
            _ => return false,
        };
        let mut want = vec!["name", "timeout-minutes", "uses", "with"];
        want.push(if gate.is_some() { "if" } else { "id" });
        let mut have: Vec<_> = object.keys().map(String::as_str).collect();
        have.sort_unstable();
        want.sort_unstable();
        name == format!("{word} apt package cache for {kind}")
            && have == want
            && step["uses"] == action
            && step["with"] == with
            && step["timeout-minutes"] == 3
            && gate.is_none_or(|gate| step["if"] == gate)
            && (word == "Save" || step["id"] == format!("apt-{kind}"))
    })
}

const CACHE_KEY: &str =
    "${{ runner.os }}-${{ runner.arch }}-${{ runner.environment }}-${{ hashFiles('.github/ci-apt-sums.txt') }}";

/// Every install step restores its package files first and only a run on main saves them after a miss.
#[test]
fn host_package_steps_take_their_files_from_the_cache() {
    let wf = workflow();
    for (id, name, kind) in [
        (
            "postgres-fixtures-build",
            "Install bubblewrap for the archive",
            "bubblewrap",
        ),
        ("rust", "Install bubblewrap for the archive", "bubblewrap"),
        (
            "rust-test",
            "Install bubblewrap for the archive",
            "bubblewrap",
        ),
        ("rust-worker", "Install protobuf compiler", "protobuf"),
        ("rust-worker-guard", "Install protobuf compiler", "protobuf"),
        ("rust-spike", "Install protobuf compiler", "protobuf"),
        ("ui", "Install bubblewrap for the jail", "bubblewrap"),
    ] {
        let job_steps = steps(&jobs(&wf)[id]);
        let at = job_steps.iter().position(|s| s["name"] == name).unwrap();
        let (restore, save) = (job_steps[at - 1], job_steps[at + 1]);
        let path = format!("~/apt-archives/{kind}");
        let key = format!("apt-{kind}-{CACHE_KEY}");
        assert_eq!(restore["uses"], "actions/cache/restore@v4", "{id}");
        assert_eq!(restore["with"]["path"], path, "{id}");
        assert_eq!(restore["with"]["key"], key, "{id}");
        assert_eq!(save["uses"], "actions/cache/save@v4", "{id}");
        assert_eq!(save["with"]["path"], path, "{id}");
        assert_eq!(save["with"]["key"], key, "{id}");
        let (restore_id, gate) = (
            restore["id"].as_str().unwrap(),
            save["if"].as_str().unwrap(),
        );
        assert_eq!(
            gate,
            format!(
                "github.ref == 'refs/heads/main' && steps.{restore_id}.outputs.cache-hit != 'true'"
            ),
            "{id}"
        );
    }
}

/// The repository keeps one checksum for each package file of the image, and the install asks for a new
/// package index only after an install with the image's own index failed.
#[test]
fn host_package_files_are_checked_against_the_repository_list() {
    let sums = std::fs::read_to_string(super::root().join(".github/ci-apt-sums.txt")).unwrap();
    let line = Regex::new(r"^[0-9a-f]{64}  [a-z0-9][a-z0-9.+-]*_[^/ ]+_amd64\.deb$").unwrap();
    for name in ["bubblewrap_", "protobuf-compiler_", "libprotobuf-dev_"] {
        assert!(sums.lines().any(|l| l.contains(name)), "{name}");
    }
    assert!(sums.lines().all(|l| line.is_match(l)), "{sums}");
    let wf = workflow();
    let step = step_named(&jobs(&wf)["rust-worker"], "Install protobuf compiler").unwrap();
    let script = step["with"]["command"].as_str().unwrap();
    assert!(script.contains(r#"if [ "$updated" = 0 ] && [ "$try" != 1 ]; then"#));
    assert!(script.contains(r#"-o Dir::Cache::archives="$archives""#));
}

/// A cached file stays only when its sha256 is in the list; any other file is removed and named.
#[cfg(unix)]
#[test]
fn a_cached_file_that_does_not_match_the_list_is_dropped() {
    use sha2::{Digest, Sha256};
    let wf = workflow();
    let step = step_named(&jobs(&wf)["rust-worker"], "Install protobuf compiler").unwrap();
    let script = step["with"]["command"].as_str().unwrap();
    let home = tempfile::tempdir().unwrap();
    let archives = home.path().join("apt-archives/protobuf");
    std::fs::create_dir_all(home.path().join(".github")).unwrap();
    std::fs::create_dir_all(&archives).unwrap();
    let sum = format!("{:x}", Sha256::digest(b"good"));
    let list = format!("{sum}  good_1_amd64.deb\n{sum}  forged_1_amd64.deb\n");
    std::fs::write(home.path().join(".github/ci-apt-sums.txt"), list).unwrap();
    for (name, body) in [
        ("good_1_amd64.deb", "good"),
        ("forged_1_amd64.deb", "other"),
        ("extra_1_amd64.deb", "good"),
    ] {
        std::fs::write(archives.join(name), body).unwrap();
    }
    let stub = "command() { return 1; }\ntest() { return 1; }\nsudo() { echo \"INSTALL-SEES $(cd \"$HOME/apt-archives/protobuf\" && echo *.deb)\"; }\n";
    let output = Command::new("bash")
        .args(["-euo", "pipefail", "-c", &format!("{stub}\n{script}")])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("CI_APT_TARGET", "protobuf")
        .env("HOME", home.path())
        .env("GITHUB_WORKSPACE", home.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let mut left: Vec<_> = std::fs::read_dir(&archives)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".deb"))
        .collect();
    left.sort();
    assert_eq!(left, ["good_1_amd64.deb"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains(&format!("CI-APT-SUM {sum}  extra_1_amd64.deb")),
        "{stdout}"
    );
    assert!(stdout.contains("forged_1_amd64.deb"), "{stdout}");
    // The install starts with only the listed file present: the dropped ones are fetched fresh by
    // apt, and the job does not fail for them.
    let sees: Vec<_> = stdout
        .lines()
        .filter(|line| line.starts_with("INSTALL-SEES"))
        .collect();
    assert!(!sees.is_empty(), "{stdout}");
    assert!(
        sees.iter()
            .all(|line| *line == "INSTALL-SEES good_1_amd64.deb"),
        "{sees:?}"
    );
}

/// Any other step of the kind is not let through: another path, action, key, condition or extra field.
#[test]
fn only_the_exact_apt_package_cache_steps_are_let_through_the_cache_guards() {
    let wf = workflow();
    let job_steps = steps(&jobs(&wf)["rust-worker"]);
    let restore = job_steps
        .iter()
        .find(|s| s["name"] == "Restore apt package cache for protobuf")
        .unwrap();
    assert!(is_apt_package_cache(restore));
    for (field, value) in [
        ("uses", json!("actions/cache@v4")),
        ("name", json!("Restore apt package cache for jq")),
        ("if", json!("always()")),
        ("continue-on-error", json!(true)),
        ("timeout-minutes", json!(30)),
        (
            "with",
            json!({"path": "~/apt-archives/protobuf", "key": "apt"}),
        ),
        (
            "with",
            json!({"path": "rust/target", "key": "apt-protobuf"}),
        ),
    ] {
        let mut changed = (*restore).clone();
        changed[field] = value;
        assert!(!is_apt_package_cache(&changed), "{field}");
    }
    let mut extra = (*restore).clone();
    extra["with"]["restore-keys"] = json!("apt-");
    assert!(!is_apt_package_cache(&extra));
    let save = job_steps
        .iter()
        .find(|s| s["name"] == "Save apt package cache for protobuf")
        .unwrap();
    assert!(is_apt_package_cache(save));
    let mut ungated = (*save).clone();
    ungated["if"] = json!("github.ref == 'refs/heads/main'");
    assert!(!is_apt_package_cache(&ungated));
    let build_cache = json!({"uses": "actions/cache@v4", "if": "env.CI_SELF_HOSTED_RUN != '1'",
        "with": {"path": "rust/target", "key": "k"}});
    assert!(!is_apt_package_cache(&build_cache));
}
