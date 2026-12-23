//! Fetch the CI policy binary of the comparison base, refusing it unless its origin and SHA-256 hold.
//!
//! The workflow compiles this one file with `rustc` from the base commit before any Cargo build, so it
//! uses only the standard library and the runner image's `gh`, `sha256sum`, `tar` and `timeout`.

use std::{env, ffi::OsStr, fs, path::Path, process::Command};

/// The only workflow whose push runs may publish the binary.
pub const WORKFLOW: &str = ".github/workflows/tests.yml";
/// Display name of the only job whose success admits a published binary.
pub const PUBLISHER: &str = "Publish the CI policy binary";
/// Artifact of a push to main: the binary and its digest.
pub const MAIN_ARTIFACT: &str = "ci-policy-main";
/// Artifact handed from select to ci-gate inside one run; its digest is a select job output.
pub const RUN_ARTIFACT: &str = "ci-policy-run";
/// The binary travels in a tar archive: artifacts drop file modes, tar keeps the execute bit.
const BINARY: &str = "plangraph";
/// The archive holding the binary.
pub const ARCHIVE: &str = "plangraph.tar";
/// The published file with the archive's SHA-256.
pub const DIGEST: &str = "plangraph.tar.sha256";

/// `ci-base-policy DIR`: extract the verified binary into DIR, or warn and exit 1 so the caller compiles.
pub fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let [into] = args.as_slice() else {
        eprintln!("usage: ci-base-policy DIR");
        std::process::exit(2);
    };
    match fetch(Path::new(into)) {
        Ok(source) => println!("Base CI policy binary: {source}"),
        Err(reason) => {
            let reason = reason.replace(['\r', '\n'], " ");
            println!("::warning title=Base CI policy binary::{reason}; compiling the base policy");
            std::process::exit(1);
        }
    }
}

/// Take the binary select handed over, else the one the base commit's push to main published.
fn fetch(into: &Path) -> Result<String, String> {
    let handed = env::var("RUN_POLICY_SHA256").unwrap_or_default();
    let dir = into.join("artifact");
    if !handed.is_empty() {
        download(&variable("GITHUB_RUN_ID")?, RUN_ARTIFACT, &dir)?;
        install(&dir.join(ARCHIVE), &handed, into)?;
        return Ok("handed over by the select job of this run".into());
    }
    let run = publisher_run()?;
    download(&run, MAIN_ARTIFACT, &dir)?;
    let digest = fs::read_to_string(dir.join(DIGEST))
        .map_err(|error| format!("the published digest is missing: {error}"))?;
    let digest = digest.split_whitespace().next().unwrap_or_default();
    install(&dir.join(ARCHIVE), digest, into)?;
    Ok(format!("published by push run {run}"))
}

/// Find a push run on main of exactly the base commit whose publisher job has succeeded.
///
/// The run itself may still be going. A run of another event, such as a pull request, never counts.
fn publisher_run() -> Result<String, String> {
    let repository = variable("GITHUB_REPOSITORY")?;
    let id = variable("GITHUB_REPOSITORY_ID")?;
    let base = variable("BASE_SHA")?;
    let runs = gh(&[
        "api",
        &format!("repos/{repository}/actions/workflows/tests.yml/runs?event=push&branch=main&head_sha={base}&per_page=20"),
        "--jq",
        ".workflow_runs[] | [.id, .repository.id, .head_repository.id, .path, .event, .head_branch, .head_sha] | @tsv",
    ])?;
    for line in runs.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        let [run, owner, head_owner, path, event, branch, head] = fields[..] else {
            continue;
        };
        if owner != id
            || head_owner != id
            || path.split('@').next() != Some(WORKFLOW)
            || event != "push"
            || branch != "main"
            || head != base
        {
            continue;
        }
        let jobs = gh(&[
            "api",
            &format!("repos/{repository}/actions/runs/{run}/jobs?filter=latest&per_page=100"),
            "--jq",
            ".jobs[] | [.name, .conclusion] | @tsv",
        ])?;
        if jobs
            .lines()
            .any(|job| job.split_once('\t') == Some((PUBLISHER, "success")))
        {
            return Ok(run.to_owned());
        }
    }
    Err(format!("no push run on main has published for base {base}"))
}

/// Download one named artifact of one run into an empty directory.
fn download(run: &str, name: &str, dir: &Path) -> Result<(), String> {
    let repository = variable("GITHUB_REPOSITORY")?;
    let _ = fs::remove_dir_all(dir);
    let dir = dir.to_str().ok_or("the download path is not UTF-8")?;
    gh(&[
        "run",
        "download",
        run,
        "--repo",
        &repository,
        "--name",
        name,
        "--dir",
        dir,
    ])
    .map(drop)
    .map_err(|error| format!("artifact {name} of run {run} is unavailable: {error}"))
}

/// Extract the binary from the archive only when the archive's SHA-256 is the expected one.
fn install(archive: &Path, expected: &str, into: &Path) -> Result<(), String> {
    if expected.len() != 64 || !expected.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("the expected SHA-256 is missing or malformed".into());
    }
    let actual = output("sha256sum", &[archive.as_os_str()])?;
    if actual.split_whitespace().next() != Some(expected) {
        return Err("the SHA-256 of the archive differs from the expected one".into());
    }
    let member = [
        OsStr::new("-xf"),
        archive.as_os_str(),
        OsStr::new("-C"),
        into.as_os_str(),
        OsStr::new(BINARY),
    ];
    output("tar", &member).map(drop)
}

/// Read a required workflow variable.
fn variable(name: &str) -> Result<String, String> {
    env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{name} is not set"))
}

/// Run one bounded GitHub CLI call.
fn gh(args: &[&str]) -> Result<String, String> {
    let bounded: Vec<&OsStr> = ["120", "gh"].iter().chain(args).map(OsStr::new).collect();
    output("timeout", &bounded)
}

/// Return a successful command's text output, or its error text.
fn output(program: &str, args: &[&OsStr]) -> Result<String, String> {
    let result = Command::new(program)
        .args(args)
        .output()
        .map_err(|error| format!("{program}: {error}"))?;
    if !result.status.success() {
        return Err(format!(
            "{program} failed ({}): {}",
            result.status,
            String::from_utf8_lossy(&result.stderr).trim()
        ));
    }
    String::from_utf8(result.stdout).map_err(|error| error.to_string())
}
