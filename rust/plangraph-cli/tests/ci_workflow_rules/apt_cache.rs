//! The package cache of the host install steps: where it runs, what it holds and what it lets through.
use crate::{jobs, step_named, steps, workflow};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::process::Command;
use std::sync::OnceLock;

const HOSTED: &str = "runner.environment == 'github-hosted'";
const SUMS_OPEN: &str = "<<'SUMS'\n";

fn installer_script(wf: &Value) -> String {
    let step = step_named(&jobs(wf)["rust-worker"], "Install protobuf compiler").unwrap();
    step["with"]["command"].as_str().unwrap().to_owned()
}

/// The checksum list inside the install command, and the digest the cache keys end with.
fn sums_and_digest(script: &str) -> (String, String) {
    let from = script.find(SUMS_OPEN).unwrap() + SUMS_OPEN.len();
    let to = from + script[from..].find("\nSUMS\n").unwrap() + 1;
    let sums = script[from..to].to_owned();
    let digest = format!("{:x}", Sha256::digest(sums.as_bytes()));
    (sums, digest[..16].to_owned())
}

fn key_of(kind: &str, digest: &str) -> String {
    format!("apt-{kind}-${{{{ runner.os }}}}-sums-{digest}")
}

/// The only cache steps the guards over cache steps let through besides the build cache: the restore and the
/// save of the apt package files of one kind, by exact name, action, path, key, field set and condition. The
/// restore runs on GitHub-hosted runners only, the save only there, on main, after a miss and after an install
/// that stored verified files.
pub(crate) fn is_apt_package_cache(step: &Value) -> bool {
    let Some(object) = step.as_object() else {
        return false;
    };
    static DIGEST: OnceLock<String> = OnceLock::new();
    let digest = DIGEST.get_or_init(|| sums_and_digest(&installer_script(&workflow())).1);
    let name = step["name"].as_str().unwrap_or_default();
    ["bubblewrap", "protobuf"].into_iter().any(|kind| {
        let with = json!({
            "path": format!("~/apt-archives/{kind}"),
            "key": key_of(kind, digest),
        });
        let restore = name == format!("Restore apt package cache for {kind}");
        let save = name == format!("Save apt package cache for {kind}");
        let condition = step["if"].as_str().unwrap_or_default();
        let mut want = vec!["if", "name", "timeout-minutes", "uses", "with"];
        if restore {
            want.push("id");
        }
        let mut have: Vec<_> = object.keys().map(String::as_str).collect();
        have.sort_unstable();
        want.sort_unstable();
        have == want
            && (restore || save)
            && step["with"] == with
            && step["timeout-minutes"] == 3
            && if restore {
                step["uses"] == "actions/cache/restore@v4"
                    && step["id"] == format!("apt-{kind}")
                    && (condition == HOSTED || condition.ends_with(&format!(" && {HOSTED}")))
            } else {
                step["uses"] == "actions/cache/save@v4"
                    && condition
                        == format!(
                            "{HOSTED} && github.ref == 'refs/heads/main' && steps.apt-{kind}.outputs.cache-hit != 'true' && env.CI_APT_STORED_{kind} == '1'"
                        )
            }
    })
}

/// A job holds one restore directly before its installer and one save directly after it, and no other apt
/// cache step; the restore runs under the installer's own condition and the hosted-runner test.
pub(crate) fn assert_apt_cache_wraps_installer(job: &Value, name: &str, kind: &str, target: &str) {
    let list = steps(job);
    let at = list.iter().position(|s| s["name"] == name).unwrap();
    assert_eq!(list[at]["env"]["CI_APT_TARGET"], target, "{name}");
    let found: Vec<_> = (0..list.len())
        .filter(|i| is_apt_package_cache(list[*i]))
        .collect();
    assert_eq!(found, [at - 1, at + 1], "{name}");
    let (restore, save) = (list[at - 1], list[at + 1]);
    assert_eq!(
        restore["name"],
        format!("Restore apt package cache for {kind}")
    );
    assert_eq!(save["name"], format!("Save apt package cache for {kind}"));
    let expected = match list[at]["if"].as_str() {
        Some(install) if install.contains("||") => format!("({install}) && {HOSTED}"),
        Some(install) => format!("{install} && {HOSTED}"),
        None => HOSTED.to_owned(),
    };
    assert_eq!(restore["if"], expected, "{name}");
}

pub(crate) const INSTALLERS: [(&str, &str, &str, &str); 7] = [
    (
        "postgres-fixtures-build",
        "Install bubblewrap for the archive",
        "bubblewrap",
        "archive",
    ),
    (
        "rust",
        "Install bubblewrap for the archive",
        "bubblewrap",
        "archive",
    ),
    (
        "rust-test",
        "Install bubblewrap for the archive",
        "bubblewrap",
        "archive",
    ),
    (
        "rust-worker",
        "Install protobuf compiler",
        "protobuf",
        "protobuf",
    ),
    (
        "rust-worker-guard",
        "Install protobuf compiler",
        "protobuf",
        "protobuf",
    ),
    (
        "rust-spike",
        "Install protobuf compiler",
        "protobuf",
        "protobuf",
    ),
    (
        "ui",
        "Install bubblewrap for the jail",
        "bubblewrap",
        "jail",
    ),
];

/// Every install step restores its package files first and only a hosted run on main saves them, after a miss
/// and after an install that stored verified files; the checksum list and both keys' digest are in the workflow.
#[test]
fn host_package_steps_take_their_files_from_the_cache() {
    let wf = workflow();
    let jobs = jobs(&wf);
    for (id, name, kind, target) in INSTALLERS {
        assert_apt_cache_wraps_installer(&jobs[id], name, kind, target);
    }
    assert_apt_cache_wraps_installer(
        &jobs["postgres-fixtures"],
        "Install bubblewrap for the archive",
        "bubblewrap",
        "archive",
    );
    let (sums, digest) = sums_and_digest(&installer_script(&wf));
    assert_eq!(sums.lines().count(), 7);
    let text = std::fs::read_to_string(crate::root().join(".github/workflows/tests.yml")).unwrap();
    assert!(
        !text.contains("ci-apt-sums"),
        "the list lives in the workflow"
    );
    assert!(
        text.matches(&format!("-sums-{digest}")).count() >= 2,
        "{digest}"
    );
    // The push reuse check counts both apt keys, so the first main push is not skipped while they are missing.
    let env = steps(&jobs["select"])
        .into_iter()
        .map(|s| s["env"].clone())
        .find(|e| e["CACHE_KEY_APT_BUBBLEWRAP"].is_string())
        .unwrap();
    for (var, kind) in [
        ("CACHE_KEY_APT_BUBBLEWRAP", "bubblewrap"),
        ("CACHE_KEY_APT_PROTOBUF", "protobuf"),
    ] {
        assert_eq!(env[var], key_of(kind, &digest), "{var}");
        assert!(text.contains(&format!("${var}")), "{var}");
    }
}

/// The checksum list names every package file of the image, and the install refreshes the package index only
/// after an install with the image's own index failed, keeping its three refreshes inside the step deadline.
#[test]
fn host_package_files_are_checked_against_the_repository_list() {
    let wf = workflow();
    let script = installer_script(&wf);
    let (sums, _) = sums_and_digest(&script);
    let line =
        regex::Regex::new(r"^[0-9a-f]{64}  [a-z0-9][a-z0-9.+-]*_[^/ ]+_amd64\.deb$").unwrap();
    for name in ["bubblewrap_", "protobuf-compiler_", "libprotobuf-dev_"] {
        assert!(sums.lines().any(|l| l.contains(name)), "{name}");
    }
    assert!(sums.lines().all(|l| line.is_match(l)), "{sums}");
    assert!(script.contains(r#"if [ "$try" = 1 ] && [ "$cached" = 1 ]; then"#));
    assert!(script.contains("mode=(--no-download)"));
    assert!(script.contains(r#"if [ "$updated" = 0 ]; then"#));
    assert!(script.contains(r#"-o Dir::Cache::archives="$work""#));
    // Three tries of at most 15+65+125 seconds, the later ones reusing one refresh: 470 seconds.
    assert!(script.contains("timeout -k 5s 120 apt-get install"));
    assert_eq!(script.matches("for try in 1 2 3").count(), 1);
}

#[cfg(unix)]
struct Run {
    code: Option<i32>,
    stdout: String,
    store: Vec<String>,
    env: String,
}

/// Run the installer for the protobuf kind with a stub `sudo`: the install "downloads" the files named in
/// `downloads` into the folder apt was told to use.
#[cfg(unix)]
fn run_installer(cached: &[(&str, &str)], downloads: &[(&str, &str)], list: &str) -> Run {
    let wf = workflow();
    let script = installer_script(&wf);
    let (sums, _) = sums_and_digest(&script);
    let script = script.replace(&sums, list);
    let home = tempfile::tempdir().unwrap();
    let store = home.path().join("apt-archives/protobuf");
    std::fs::create_dir_all(&store).unwrap();
    for (name, body) in cached {
        std::fs::write(store.join(name), body).unwrap();
    }
    std::fs::create_dir(store.join("dir_1_amd64.deb")).unwrap();
    std::os::unix::fs::symlink("/etc/hostname", store.join("link_1_amd64.deb")).unwrap();
    let mut stub = String::from(
        "command() { return 1; }\ntest() { return 1; }\nsudo() {\n  case \" $* \" in *\" apt-get install \"*) ;; *) return 0 ;; esac\n  for a in \"$@\"; do case \"$a\" in Dir::Cache::archives=*) d=${a#Dir::Cache::archives=} ;; esac; done\n  echo \"INSTALL-SEES $(cd \"$d\" && echo *.deb)\"\n  case \" $* \" in *\" --no-download \"*) echo INSTALL-ARGS --no-download ;; esac\n",
    );
    for (name, body) in downloads {
        stub.push_str(&format!("  printf '%s' '{body}' > \"$d/{name}\"\n"));
    }
    stub.push_str("}\n");
    let env = home.path().join("github-env");
    std::fs::write(&env, "").unwrap();
    let output = Command::new("bash")
        .args(["-euo", "pipefail", "-c", &format!("{stub}\n{script}")])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("CI_APT_TARGET", "protobuf")
        .env("HOME", home.path())
        .env("RUNNER_TEMP", home.path())
        .env("GITHUB_ENV", &env)
        .output()
        .unwrap();
    let mut left: Vec<_> = std::fs::read_dir(&store)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    Run {
        code: output.status.code(),
        stdout: String::from_utf8(output.stdout).unwrap(),
        store: left,
        env: std::fs::read_to_string(&env).unwrap(),
    }
}

fn sum_of(body: &str) -> String {
    format!("{:x}", Sha256::digest(body.as_bytes()))
}

/// A cached entry stays only when it is a regular file whose sha256 is listed; anything else (a wrong file,
/// an unlisted name, a directory or a link named like a package) is removed and the install downloads the file
/// fresh, verified against the list before it is stored for the save.
#[cfg(unix)]
#[test]
fn a_cached_file_that_does_not_match_the_list_is_dropped() {
    let list = format!(
        "{}  good_1_amd64.deb\n{}  forged_1_amd64.deb\n",
        sum_of("good"),
        sum_of("good")
    );
    let cached = [
        ("good_1_amd64.deb", "good"),
        ("forged_1_amd64.deb", "other"),
        ("extra_1_amd64.deb", "good"),
    ];
    let run = run_installer(&cached, &[("forged_1_amd64.deb", "good")], &list);
    assert_eq!(run.code, Some(0), "{}", run.stdout);
    // Cached files are installed from alone: no download and no package index refresh.
    assert!(
        run.stdout.contains("INSTALL-ARGS --no-download"),
        "{}",
        run.stdout
    );
    for name in [
        "forged_1_amd64.deb",
        "extra_1_amd64.deb",
        "dir_1_amd64.deb",
        "link_1_amd64.deb",
    ] {
        assert!(
            run.stdout.contains(&format!("CI-APT-REJECTED {name}")),
            "{}",
            run.stdout
        );
    }
    // The install saw only the verified cached file; the replacement came from the download.
    assert!(
        run.stdout.contains("INSTALL-SEES good_1_amd64.deb\n"),
        "{}",
        run.stdout
    );
    assert_eq!(run.store, ["forged_1_amd64.deb", "good_1_amd64.deb"]);
    assert!(run.env.contains("CI_APT_STORED_protobuf=1"), "{}", run.env);
}

/// A downloaded file that the list does not carry is named with its hash after the download, and the run
/// stores nothing for the save; a hash of a rejected cached file is never printed as a hash to promote.
#[cfg(unix)]
#[test]
fn a_new_package_version_is_named_after_the_download_and_not_saved() {
    let list = format!("{}  good_1_amd64.deb\n", sum_of("good"));
    let run = run_installer(
        &[("extra_1_amd64.deb", "bad")],
        &[("good_1_amd64.deb", "good"), ("new_2_amd64.deb", "fresh")],
        &list,
    );
    assert_eq!(run.code, Some(0), "{}", run.stdout);
    let promoted = format!("CI-APT-NEW-SUM {}  new_2_amd64.deb", sum_of("fresh"));
    assert!(run.stdout.contains(&promoted), "{}", run.stdout);
    assert!(
        run.stdout.contains("CI-APT-REJECTED extra_1_amd64.deb"),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains(&sum_of("bad")), "{}", run.stdout);
    assert!(!run.env.contains("CI_APT_STORED"), "{}", run.env);
}

/// Any other step of the kind is not let through: another path, action, key, condition or extra field, and
/// a lookalike restore does not count as the build cache of a hosted job.
#[test]
fn only_the_exact_apt_package_cache_steps_are_let_through_the_cache_guards() {
    let wf = workflow();
    let job = &jobs(&wf)["rust-worker"];
    let job_steps = steps(job);
    let restore = job_steps
        .iter()
        .find(|s| s["name"] == "Restore apt package cache for protobuf")
        .unwrap();
    assert!(is_apt_package_cache(restore));
    assert_eq!(restore["if"], HOSTED);
    for (field, value) in [
        ("uses", json!("actions/cache@v4")),
        ("name", json!("Restore apt package cache for jq")),
        ("if", json!("always()")),
        ("if", json!("env.CI_SELF_HOSTED_RUN != '1'")),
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
    for condition in [
        "github.ref == 'refs/heads/main'",
        "github.ref == 'refs/heads/main' && steps.apt-protobuf.outputs.cache-hit != 'true'",
    ] {
        let mut weaker = (*save).clone();
        weaker["if"] = json!(condition);
        assert!(!is_apt_package_cache(&weaker), "{condition}");
    }
    let build_cache = json!({"uses": "actions/cache@v4", "if": "env.CI_SELF_HOSTED_RUN != '1'",
        "with": {"path": "rust/target", "key": "k"}});
    assert!(!is_apt_package_cache(&build_cache));
}
