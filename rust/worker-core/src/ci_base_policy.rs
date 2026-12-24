//! Fetch the CI policy binary of the comparison base, refusing it unless its origin and SHA-256 hold.
//!
//! The workflow compiles this one file with `rustc` from the base commit before any Cargo build, so it
//! uses only the standard library and the runner image's `git`, `gh`, `sha256sum`, `unzip`, `tar`
//! and `timeout`.

use std::time::{Duration, Instant};
use std::{env, ffi::OsStr, fs, path::Path, process::Command, process::Stdio};

/// The only workflow whose push runs may publish the binary.
pub const WORKFLOW: &str = ".github/workflows/tests.yml";
/// Display name of the only job whose success admits a published binary.
pub const PUBLISHER: &str = "Publish the CI policy binary";
/// Artifact of a push to main: the binary and its digest.
pub const MAIN_ARTIFACT: &str = "ci-policy-main";
/// Artifact handed from select to ci-gate inside one run; its digest is a select job output.
pub const RUN_ARTIFACT: &str = "ci-policy-run";
/// Display name of the job whose hand-over a later queue entry may take.
pub const SELECT_JOB: &str = "Select suites for this change";
/// Its step that fetches or builds the base binary.
pub const BUILD_STEP: &str = "Build the base CI policy";
/// Its step that uploads RUN_ARTIFACT, before any step of the candidate checkout.
pub const HAND_OVER_STEP: &str = "Hand the base CI policy to ci-gate";
/// How the next step's name begins: `<this><artifact id> sha256 <digest>`, the upload step's outputs.
pub const HANDED_OVER: &str = "Handed over artifact ";
/// The ref GitHub builds a queue entry on: `.../pr-<number>-<the commit the entry is based on>`.
const QUEUE_REF: &str = "gh-readonly-queue/main/pr-";
/// What the git reads, the lookup and the download for the entry ahead may take together.
const QUEUE_LIMIT: Duration = Duration::from_secs(60);
/// Path prefixes of what the selector is built from. `ci select-by-base` also builds the candidate's
/// program when one changed, and a queue entry's program is not taken over such a change. Cargo.lock
/// and the toolchain pin are not on it: the selector matches their names and never reads them.
pub const SOURCES: [&str; 18] = [
    "rust/plangraph-cli/Cargo.toml",
    "rust/plangraph-cli/src/ci_select/",
    "rust/plangraph-cli/src/ci_watch/github.rs",
    "rust/plangraph-cli/src/deploy_manifest/scan.rs",
    "rust/plangraph-cli/src/fast_check_packages.rs",
    "rust/plangraph-cli/src/land/main_gh.rs",
    "rust/plangraph-cli/src/lib.rs",
    "rust/plangraph-cli/src/live_page.rs",
    "rust/plangraph-cli/src/main.rs",
    "rust/plangraph-cli/src/writer_gates.rs",
    "rust/worker-core/src/ci_docs_only.rs",
    "rust/worker-core/src/git",
    "rust/worker-core/src/host_command",
    "rust/worker-core/src/writer_docs_map",
    "rust/worker-core/src/ci_base_policy.rs",
    "rust/plangraph-cli/build.rs",
    "rust/plangraph-cli/src/runner",
    WORKFLOW,
];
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
        verify(&dir.join(ARCHIVE), &handed)?;
        extract(&dir.join(ARCHIVE), into)?;
        return Ok("handed over by the select job of this run".into());
    }
    let run = match publisher_run() {
        Ok(run) => run,
        Err(reason) if env::var("GITHUB_EVENT_NAME").is_ok_and(|event| event == "merge_group") => {
            return queue_ahead(into)
                .map_err(|ahead| format!("{reason}; the queue entry ahead: {ahead}"));
        }
        Err(reason) => return Err(reason),
    };
    download(&run, MAIN_ARTIFACT, &dir)?;
    let digest = fs::read_to_string(dir.join(DIGEST))
        .map_err(|error| format!("the published digest is missing: {error}"))?;
    let digest = digest.split_whitespace().next().unwrap_or_default();
    verify(&dir.join(ARCHIVE), digest)?;
    extract(&dir.join(ARCHIVE), into)?;
    Ok(format!("published by push run {run}"))
}

/// Find a push run on main of exactly the base commit whose publisher job has succeeded.
///
/// The run itself may still be going. A run of another event, such as a pull request, never counts.
fn publisher_run() -> Result<String, String> {
    let repository = variable("GITHUB_REPOSITORY")?;
    let base = variable("BASE_SHA")?;
    for (run, event, branch) in runs_at("event=push&branch=main", &base, None)? {
        if event != "push" || branch != "main" {
            continue;
        }
        let jobs = gh(
            &[
                "api",
                &format!("repos/{repository}/actions/runs/{run}/jobs?filter=latest&per_page=100"),
                "--jq",
                ".jobs[] | [.name, .conclusion] | @tsv",
            ],
            None,
        )?;
        if jobs
            .lines()
            .any(|job| job.split_once('\t') == Some((PUBLISHER, "success")))
        {
            return Ok(run);
        }
    }
    Err(format!("no push run on main has published for base {base}"))
}

/// The tests workflow's runs of this repository at exactly `head`, as (run, event, head branch).
fn runs_at(
    filter: &str,
    head: &str,
    until: Option<Instant>,
) -> Result<Vec<(String, String, String)>, String> {
    let repository = variable("GITHUB_REPOSITORY")?;
    let id = variable("GITHUB_REPOSITORY_ID")?;
    let runs = gh(&[
        "api",
        &format!("repos/{repository}/actions/workflows/tests.yml/runs?{filter}&head_sha={head}&per_page=20"),
        "--jq",
        ".workflow_runs[] | [.id, .repository.id, .head_repository.id, .path, .event, .head_branch, .head_sha] | @tsv",
    ], until)?;
    let mut ours = Vec::new();
    for line in runs.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        let [run, owner, head_owner, path, event, branch, commit] = fields[..] else {
            continue;
        };
        if owner == id
            && head_owner == id
            && path.split('@').next() == Some(WORKFLOW)
            && commit == head
        {
            ours.push((run.to_owned(), event.to_owned(), branch.to_owned()));
        }
    }
    Ok(ours)
}

/// Take the program that the queue entry ahead handed to its own ci-gate.
///
/// The entry built it, or took it, for its own base. It serves here only when that entry changed
/// nothing the program is built from, so this run's base would compile the same program, and only
/// as the artifact its upload step itself reported. One attempt, within QUEUE_LIMIT: whatever is
/// not there yet is compiled instead.
fn queue_ahead(into: &Path) -> Result<String, String> {
    let until = Some(Instant::now() + QUEUE_LIMIT);
    let base = variable("BASE_SHA")?;
    let entry_base = unchanged_entry_base(&base, until)?;
    let queue_ref = |branch: &str| {
        branch
            .strip_prefix(QUEUE_REF)
            .and_then(|entry| entry.split_once('-'))
            .is_some_and(|(_, onto)| onto == entry_base)
    };
    let (run, ..) = runs_at("event=merge_group", &base, until)?
        .into_iter()
        .find(|(_, event, branch)| event == "merge_group" && queue_ref(branch))
        .ok_or_else(|| format!("no merge queue run of {base} on {entry_base}"))?;
    let (artifact, digest) = handed_over(&run, until)?;
    check_artifact(&artifact, &run, &base, until)?;
    let dir = into.join("artifact");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let zip = dir.join("artifact.zip");
    download_zip(&artifact, &zip, until)?;
    verify(&zip, &digest)?;
    let unpack = [
        OsStr::new("-q"),
        zip.as_os_str(),
        OsStr::new(ARCHIVE),
        OsStr::new("-d"),
        dir.as_os_str(),
    ];
    output("unzip", &unpack)?;
    extract(&dir.join(ARCHIVE), into)?;
    Ok(format!(
        "handed on by the queue entry ahead, run {run}, for its base {entry_base}"
    ))
}

/// The base of the queue entry whose merge commit is `commit`, when that entry left the program alone.
fn unchanged_entry_base(commit: &str, until: Option<Instant>) -> Result<String, String> {
    let line = git(&["rev-list", "--parents", "--max-count=1", commit], until)?;
    let [_, base, _] = line.split_whitespace().collect::<Vec<_>>()[..] else {
        return Err(format!("{commit} is no merge commit of the queue"));
    };
    let changed = git(
        &["diff", "--no-renames", "--name-only", "-z", base, commit],
        until,
    )?;
    let built_from = |path: &str| {
        let name = path.rsplit('/').next().unwrap_or(path);
        SOURCES.iter().any(|prefix| path.starts_with(prefix))
            || name.starts_with("rust-toolchain")
            || matches!(name, "Cargo.toml" | "Cargo.lock")
            || path.split('/').any(|part| part == ".cargo")
    };
    match changed.split('\0').find(|path| built_from(path)) {
        Some(path) => Err(format!(
            "the entry ahead changes {path}, which the program is built from"
        )),
        None => Ok(base.to_owned()),
    }
}

/// The artifact and the SHA-256 of its zip that the upload step of the run's select job reported.
///
/// The step right after the upload carries both in its name; the runner fills it from the upload
/// step's outputs, so no later upload changes it.
fn handed_over(run: &str, until: Option<Instant>) -> Result<(String, String), String> {
    let repository = variable("GITHUB_REPOSITORY")?;
    let steps = gh(&[
        "api",
        &format!("repos/{repository}/actions/runs/{run}/jobs?filter=latest&per_page=100"),
        "--jq",
        &format!(".jobs[] | select(.name == \"{SELECT_JOB}\") | .steps[] | [.name, .conclusion] | @tsv"),
    ], until)?;
    let succeeded: Vec<_> = steps
        .lines()
        .map(|line| match line.split_once('\t') {
            Some((name, "success")) => name,
            _ => "",
        })
        .collect();
    succeeded
        .windows(3)
        .find(|three| three[0] == BUILD_STEP && three[1] == HAND_OVER_STEP)
        .and_then(|three| three[2].strip_prefix(HANDED_OVER)?.split_once(" sha256 "))
        .filter(|(artifact, _)| artifact.bytes().all(|byte| byte.is_ascii_digit()))
        .map(|(artifact, digest)| {
            let digest = digest.strip_prefix("sha256:").unwrap_or(digest);
            (artifact.to_owned(), digest.to_owned())
        })
        .ok_or_else(|| format!("run {run} has not reported a handed over program"))
}

/// Accept the reported artifact only as an unexpired hand-over of that run, repository and commit.
fn check_artifact(
    artifact: &str,
    run: &str,
    head: &str,
    until: Option<Instant>,
) -> Result<(), String> {
    let repository = variable("GITHUB_REPOSITORY")?;
    let id = variable("GITHUB_REPOSITORY_ID")?;
    let endpoint = format!("repos/{repository}/actions/artifacts/{artifact}");
    let fields = "[.id, .name, .expired, .workflow_run.id, .workflow_run.repository_id, .workflow_run.head_repository_id, .workflow_run.head_sha] | @tsv";
    let record = gh(&["api", &endpoint, "--jq", fields], until)?;
    // The record in the order asked for, `false` being `expired`.
    let expected = [artifact, RUN_ARTIFACT, "false", run, &id, &id, head].join("\t");
    (record.trim_end() == expected)
        .then_some(())
        .ok_or_else(|| format!("artifact {artifact} is expired or not the hand-over of run {run}"))
}

/// The arguments of `timeout` for one call: 120 seconds, or what is left until `until`.
fn limit(until: Option<Instant>) -> Result<[String; 3], String> {
    let left = until.map(|until| until.saturating_duration_since(Instant::now()));
    // `timeout` reads zero as no limit, so nothing starts with less than a millisecond left.
    if left.is_some_and(|left| left < Duration::from_millis(1)) {
        return Err("the time for the lookup is over".into());
    }
    let seconds = left.map_or("120".into(), |left| format!("{:.3}", left.as_secs_f64()));
    Ok(["-s".into(), "KILL".into(), seconds])
}

/// Write one artifact's zip, as GitHub stored it, to a file.
fn download_zip(artifact: &str, to: &Path, until: Option<Instant>) -> Result<(), String> {
    limit(until)?;
    let repository = variable("GITHUB_REPOSITORY")?;
    let endpoint = format!("repos/{repository}/actions/artifacts/{artifact}/zip");
    let file = fs::File::create(to).map_err(|error| error.to_string())?;
    // The file may have taken its time, so the allowance is read right before the call.
    let status = Command::new("timeout")
        .args(limit(until)?)
        .args(["gh", "api", &endpoint])
        .stdout(Stdio::from(file))
        .status()
        .map_err(|error| format!("gh: {error}"))?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| format!("artifact {artifact} is unavailable: {status}"))
}

/// Read the checkout's history, ignoring replaced objects.
fn git(args: &[&str], until: Option<Instant>) -> Result<String, String> {
    bounded("git", &[&["--no-replace-objects"], args].concat(), until)
}

/// Download one named artifact of one run into an empty directory.
fn download(run: &str, name: &str, dir: &Path) -> Result<(), String> {
    let repository = variable("GITHUB_REPOSITORY")?;
    let _ = fs::remove_dir_all(dir);
    let dir = dir.to_str().ok_or("the download path is not UTF-8")?;
    gh(
        &[
            "run",
            "download",
            run,
            "--repo",
            &repository,
            "--name",
            name,
            "--dir",
            dir,
        ],
        None,
    )
    .map(drop)
    .map_err(|error| format!("artifact {name} of run {run} is unavailable: {error}"))
}

/// Accept a file only when its SHA-256 is the expected one.
fn verify(file: &Path, expected: &str) -> Result<(), String> {
    if expected.len() != 64 || !expected.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("the expected SHA-256 is missing or malformed".into());
    }
    let actual = output("sha256sum", &[file.as_os_str()])?;
    if actual.split_whitespace().next() != Some(expected) {
        return Err("the SHA-256 of the archive differs from the expected one".into());
    }
    Ok(())
}

/// Unpack the binary of a verified archive into a directory.
fn extract(archive: &Path, into: &Path) -> Result<(), String> {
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
fn gh(args: &[&str], until: Option<Instant>) -> Result<String, String> {
    bounded("gh", args, until)
}

/// Run one program under `timeout`, which kills it and its children when its limit is over.
fn bounded(program: &str, args: &[&str], until: Option<Instant>) -> Result<String, String> {
    let limit = limit(until)?;
    let all = [&limit.each_ref().map(String::as_str)[..], &[program], args].concat();
    output("timeout", &all.iter().map(OsStr::new).collect::<Vec<_>>())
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

#[cfg(all(test, unix))]
#[path = "ci_base_policy_tests.rs"]
mod tests;
