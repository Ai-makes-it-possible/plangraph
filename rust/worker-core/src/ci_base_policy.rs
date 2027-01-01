//! The workflow compiles this standalone fetcher from the base before Cargo. It verifies the policy's
//! origin and SHA-256 using the standard library and the runner's command-line tools.

use std::time::{Duration, Instant};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub const WORKFLOW: &str = ".github/workflows/tests.yml";
pub const PUBLISHER: &str = "Publish the CI policy binary";
pub const MAIN_ARTIFACT: &str = "ci-policy-main";
pub const RUN_ARTIFACT: &str = "ci-policy-run";
pub const SELECT_JOB: &str = "Select suites for this change";
pub const BUILD_STEP: &str = "Build the base CI policy";
pub const HAND_OVER_STEP: &str = "Hand the base CI policy to ci-gate";
pub const HANDED_OVER: &str = "Handed over artifact ";
const QUEUE_REF: &str = "gh-readonly-queue/main/pr-";
const FETCH_LIMIT: Duration = Duration::from_secs(60);
const MAX_ANCESTORS: usize = 10;
/// Source prefixes shared with `ci select-by-base`. The ancestor walk also checks build configuration.
pub const SOURCES: [&str; 23] = [
    "rust/plangraph-cli/Cargo.toml",
    "rust/plangraph-cli/src/ci_select/",
    "rust/plangraph-cli/src/ci_watch/github.rs",
    "rust/plangraph-cli/src/deploy_manifest/scan.rs",
    "rust/plangraph-cli/src/fast_check_packages.rs",
    "rust/plangraph-cli/src/fast_check_selector.rs",
    "rust/plangraph-cli/src/fast_check_affected.rs",
    "rust/plangraph-cli/src/fast_check_count",
    "rust/plangraph-cli/src/land/main_gh.rs",
    "rust/plangraph-cli/src/lib.rs",
    "rust/plangraph-cli/src/live_page.rs",
    "rust/plangraph-cli/src/main.rs",
    "rust/plangraph-cli/src/paths.rs",
    "rust/plangraph-cli/src/writer_gates.rs",
    "rust/worker-core/src/ci_docs_only.rs",
    "rust/worker-core/src/git",
    "rust/worker-core/src/host_command",
    "rust/worker-core/src/lockfile",
    "rust/worker-core/src/writer_docs_map",
    "rust/worker-core/src/ci_base_policy.rs",
    "rust/plangraph-cli/build.rs",
    "rust/plangraph-cli/src/runner",
    WORKFLOW,
];
const BINARY: &str = "plangraph";
pub const ARCHIVE: &str = "plangraph.tar";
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

/// Take this run's hand-over or search for a policy built from the same inputs, within one budget.
fn fetch(into: &Path) -> Result<String, String> {
    let until = Instant::now() + FETCH_LIMIT;
    let handed = env::var("RUN_POLICY_SHA256").unwrap_or_default();
    if !handed.is_empty() {
        let archive = download(&variable("GITHUB_RUN_ID")?, RUN_ARTIFACT, into, until)?;
        verify(&archive, &handed, until)?;
        extract(&archive, into, until)?;
        return Ok("handed over by the select job of this run".into());
    }
    let base = variable("BASE_SHA")?;
    let allow_queue = env::var("GITHUB_EVENT_NAME").is_ok_and(|event| event == "merge_group");
    let mut commit = base.clone();
    let mut pushes = runs_at("push", Some(&base), until)?;
    let mut queue = Vec::new();
    let mut listed_queue = false;
    for steps in 0..=MAX_ANCESTORS {
        if steps == 1 {
            pushes = runs_at("push", None, until)?;
        }
        let location = format!("at commit {commit}, {steps} steps back");
        for run in pushes.iter().filter(|run| run.commit == commit) {
            if fetch_published(&run.id, into, until)? {
                return Ok(format!("published by push run {} {location}", run.id));
            }
        }
        if steps == MAX_ANCESTORS && !allow_queue {
            break;
        }
        let (parent, is_merge) = unchanged_entry_base(&commit, until)?;
        if allow_queue && is_merge {
            if !listed_queue {
                let exact = (steps == 0).then_some(commit.as_str());
                queue = runs_at("merge_group", exact, until)?;
                listed_queue = exact.is_none();
            }
            for run in queue.iter().filter(|run| run.commit == commit) {
                if run.queue_base.as_deref() == Some(&parent) && fetch_hand_over(run, into, until)?
                {
                    return Ok(format!("handed on by merge run {} {location}", run.id));
                }
            }
        }
        commit = parent;
    }
    Err(format!(
        "no reusable CI policy within {MAX_ANCESTORS} first-parent steps of {base}"
    ))
}

/// Take the artifact when the publisher job has succeeded, even while the push is running.
fn fetch_published(run: &str, into: &Path, until: Instant) -> Result<bool, String> {
    let filter = format!(
        ".jobs[] | select(.name == \"{PUBLISHER}\" and .conclusion == \"success\") | .name"
    );
    if !jobs(run, &filter, until)?
        .lines()
        .any(|name| name == PUBLISHER)
    {
        return Ok(false);
    }
    let archive = download(run, MAIN_ARTIFACT, into, until)?;
    let digest = fs::read_to_string(archive.with_file_name(DIGEST))
        .map_err(|error| format!("the published digest is missing: {error}"))?;
    let digest = digest.split_whitespace().next().unwrap_or_default();
    verify(&archive, digest, until)?;
    extract(&archive, into, until)?;
    Ok(true)
}

struct Run {
    id: String,
    queue_base: Option<String>,
    commit: String,
}

/// List runs of this workflow and repository. A recent page is shared across all ancestors.
fn runs_at(event: &str, head: Option<&str>, until: Instant) -> Result<Vec<Run>, String> {
    let id = variable("GITHUB_REPOSITORY_ID")?;
    let branch_filter = if event == "push" { "&branch=main" } else { "" };
    let scope = head.map_or_else(
        || "per_page=100".into(),
        |sha| format!("head_sha={sha}&per_page=20"),
    );
    let endpoint = format!("workflows/tests.yml/runs?event={event}{branch_filter}&{scope}");
    let fields = ".workflow_runs[] | [.id, .repository.id, .head_repository.id, .path, .event, .head_branch, .head_sha] | @tsv";
    let runs = api(&endpoint, fields, until)?;
    let mut ours = Vec::new();
    for line in runs.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        let [run, owner, head_owner, path, kind, branch, commit] = fields[..] else {
            continue;
        };
        if owner == id
            && head_owner == id
            && path.split('@').next() == Some(WORKFLOW)
            && kind == event
            && (kind != "push" || branch == "main")
            && head.is_none_or(|head| commit == head)
            && numeric(run)
        {
            let queue_base = branch
                .strip_prefix(QUEUE_REF)
                .and_then(|entry| entry.split_once('-'))
                .filter(|(pr, _)| numeric(pr))
                .map(|(_, onto)| onto.into());
            ours.push(Run {
                id: run.into(),
                queue_base,
                commit: commit.into(),
            });
        }
    }
    Ok(ours)
}

/// Download exactly the reported artifact, verify its ZIP and unpack its policy.
fn fetch_hand_over(run: &Run, into: &Path, until: Instant) -> Result<bool, String> {
    let Some((artifact, digest)) = handed_over(&run.id, until)? else {
        return Ok(false);
    };
    let repository = variable("GITHUB_REPOSITORY")?;
    let id = variable("GITHUB_REPOSITORY_ID")?;
    let endpoint = format!("artifacts/{artifact}");
    let fields = "[.id, .name, .expired, .workflow_run.id, .workflow_run.repository_id, .workflow_run.head_repository_id, .workflow_run.head_sha] | @tsv";
    let record = api(&endpoint, fields, until)?;
    let expected = [
        &artifact,
        RUN_ARTIFACT,
        "false",
        &run.id,
        &id,
        &id,
        &run.commit,
    ]
    .join("\t");
    if record.trim_end() != expected {
        return Err(format!(
            "artifact {artifact} is expired or not the hand-over of run {}",
            run.id
        ));
    }
    let dir = into.join("artifact");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let zip = dir.join("artifact.zip");
    let url = format!("repos/{repository}/actions/{endpoint}/zip");
    download_zip(&["gh", "api", &url], until, || fs::File::create(&zip))
        .map_err(|error| format!("artifact {artifact} is unavailable: {error}"))?;
    verify(&zip, &digest, until)?;
    let args = ["-q", text_path(&zip)?, ARCHIVE, "-d", text_path(&dir)?];
    output("unzip", &args, until)?;
    extract(&dir.join(ARCHIVE), into, until)?;
    Ok(true)
}

/// Follow an unchanged first-parent edge and report if the commit can have a queue hand-over.
fn unchanged_entry_base(commit: &str, until: Instant) -> Result<(String, bool), String> {
    let line = git(&["rev-list", "--parents", "--max-count=1", commit], until)?;
    let fields: Vec<_> = line.split_whitespace().collect();
    let [head, base, ..] = fields[..] else {
        return Err(format!("{commit} has no readable first parent"));
    };
    if head != commit {
        return Err(format!("git did not resolve {commit} exactly"));
    }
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
    if let Some(path) = changed.split('\0').find(|path| built_from(path)) {
        return Err(format!(
            "commit {commit} changes {path}, which the program is built from"
        ));
    }
    Ok((base.to_owned(), fields.len() == 3))
}

/// Read the artifact ID and ZIP digest fixed by the report step immediately after upload.
fn handed_over(run: &str, until: Instant) -> Result<Option<(String, String)>, String> {
    let steps = jobs(run, &format!(
        ".jobs[] | select(.name == \"{SELECT_JOB}\" and (.conclusion == null or .conclusion == \"success\")) | (.steps[] | [.name, .conclusion] | @tsv), \"\""
    ), until)?;
    let succeeded: Vec<_> = steps
        .lines()
        .map(|line| line.strip_suffix("\tsuccess").unwrap_or_default())
        .collect();
    Ok(succeeded
        .windows(3)
        .find(|three| three[0] == BUILD_STEP && three[1] == HAND_OVER_STEP)
        .and_then(|three| three[2].strip_prefix(HANDED_OVER)?.split_once(" sha256 "))
        .filter(|(artifact, _)| numeric(artifact))
        .map(|(artifact, digest)| {
            let digest = digest.strip_prefix("sha256:").unwrap_or(digest);
            (artifact.to_owned(), digest.to_owned())
        }))
}

/// Read the current run attempt's jobs and the requested fields.
fn jobs(run: &str, fields: &str, until: Instant) -> Result<String, String> {
    let endpoint = format!("runs/{run}/jobs?filter=latest&per_page=100");
    api(&endpoint, fields, until)
}

/// Return the remaining whole milliseconds. `timeout` treats zero as unbounded.
fn remaining(until: Instant) -> Result<u128, String> {
    let millis = until.saturating_duration_since(Instant::now()).as_millis();
    (millis != 0)
        .then_some(millis)
        .ok_or_else(|| "the time for the lookup is over".into())
}

/// Create a command bounded by what is left of the budget, including its child processes.
fn timed(until: Instant) -> Result<Command, String> {
    let millis = remaining(until)?;
    let seconds = format!("{}.{:03}", millis / 1000, millis % 1000);
    let mut command = Command::new("timeout");
    command.args(["-s", "KILL", &seconds]);
    Ok(command)
}

/// Stream the ZIP to disk and take the download's allowance after opening the destination.
fn download_zip(
    args: &[&str],
    until: Instant,
    open: impl FnOnce() -> std::io::Result<fs::File>,
) -> Result<(), String> {
    remaining(until)?;
    let file = open().map_err(|error| error.to_string())?;
    let status = timed(until)?
        .args(args)
        .stdout(Stdio::from(file))
        .status()
        .map_err(|error| format!("gh: {error}"))?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| format!("gh download failed ({status})"))
}

/// Read the checkout's history, ignoring replaced objects.
fn git(args: &[&str], until: Instant) -> Result<String, String> {
    output("git", &[&["--no-replace-objects"], args].concat(), until)
}

/// Download one named artifact of one run into an empty directory.
fn download(run: &str, name: &str, into: &Path, until: Instant) -> Result<PathBuf, String> {
    let repository = variable("GITHUB_REPOSITORY")?;
    let dir = into.join("artifact");
    let _ = fs::remove_dir_all(&dir);
    let path = text_path(&dir)?;
    let scope = ["--repo", &repository, "--name", name, "--dir", path];
    let args = [&["run", "download", run][..], &scope].concat();
    output("gh", &args, until)
        .map_err(|error| format!("artifact {name} of run {run} is unavailable: {error}"))?;
    Ok(dir.join(ARCHIVE))
}

/// Accept a file only when its SHA-256 is the expected one.
fn verify(file: &Path, expected: &str, until: Instant) -> Result<(), String> {
    if expected.len() != 64 || !expected.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("the expected SHA-256 is missing or malformed".into());
    }
    let actual = output("sha256sum", &[text_path(file)?], until)?;
    if actual.split_whitespace().next() != Some(expected) {
        return Err("the SHA-256 of the archive differs from the expected one".into());
    }
    Ok(())
}

/// Unpack the binary of a verified archive into a directory.
fn extract(archive: &Path, into: &Path, until: Instant) -> Result<(), String> {
    let args = ["-xf", text_path(archive)?, "-C", text_path(into)?, BINARY];
    output("tar", &args, until)?;
    remaining(until).map(drop)
}

/// All workflow paths derive from its UTF-8 argument.
fn text_path(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| "the artifact path is not UTF-8".into())
}

/// Check that an Actions identifier is a nonempty decimal number.
fn numeric(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())
}

/// Read a required workflow variable.
fn variable(name: &str) -> Result<String, String> {
    env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{name} is not set"))
}

/// Read selected fields from this repository's Actions API.
fn api(path: &str, fields: &str, until: Instant) -> Result<String, String> {
    let repository = variable("GITHUB_REPOSITORY")?;
    let endpoint = format!("repos/{repository}/actions/{path}");
    output("gh", &["api", &endpoint, "--jq", fields], until)
}

/// Return a successful command's text output, or its error text.
fn output(program: &str, args: &[&str], until: Instant) -> Result<String, String> {
    let result = timed(until)?
        .arg(program)
        .args(args)
        .output()
        .map_err(|error| format!("{program}: {error}"))?;
    let status = result.status;
    if !status.success() {
        let stderr = String::from_utf8_lossy(&result.stderr);
        return Err(format!("{program} failed ({status}): {}", stderr.trim()));
    }
    String::from_utf8(result.stdout).map_err(|error| error.to_string())
}

#[cfg(all(test, unix))]
#[path = "ci_base_policy_tests.rs"]
mod tests;
