//! The done gates of a writer, listed once: the native head gate and the writer run this.
use crate::{ci_select::repository_guards, fast_checks::lint_commands};
use pg_worker_core::{
    host_command,
    writer_publish::{
        default_scrub_words, is_managed_repository, private_remote, publication_git,
        python_interpreter,
    },
};
use std::{
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

const USAGE: &str = "usage: plangraph ci writer-gates [--remote NAME] --base REV [--head SHA]";
const CARGO_LIMIT: Duration = Duration::from_secs(30 * 60);
const OTHER_LIMIT: Duration = Duration::from_secs(120);
/// The head gate ends this command after an hour. A child has its own process group and would
/// outlive that, so every child ends before it.
const GATE_LIMIT: Duration = Duration::from_secs(55 * 60);

/// Run every gate on the committed head and name each one that fails.
pub(crate) fn run(root: &Path, argv: &[String]) -> Result<(), String> {
    let end = Instant::now() + GATE_LIMIT;
    let (remote, argv) = match argv {
        [flag, remote, rest @ ..] if flag == "--remote" => (Some(remote.as_str()), rest),
        _ => (None, argv),
    };
    let (base, expected) = match argv {
        [flag, base] if flag == "--base" => (base, None),
        [flag, base, other, head] if flag == "--base" && other == "--head" => (base, Some(head)),
        _ => return Err(USAGE.into()),
    };
    // Relative site inputs belong to the caller's folder, which the gate leaves below.
    let from_caller = |path: std::ffi::OsString| {
        std::path::absolute(path).map_err(|error| format!("writer gates: site input: {error}"))
    };
    let rules = std::env::var_os("PLANGRAPH_SCRUB_RULES")
        .filter(|path| !path.is_empty())
        .map(from_caller)
        .transpose()?;
    let words = std::env::var_os("PLANGRAPH_SCRUB_WORDS")
        .map(from_caller)
        .transpose()?;
    // Inherited Git variables would turn every child to another repository or index.
    for variable in read(root, &["rev-parse", "--local-env-vars"])?.lines() {
        std::env::remove_var(variable);
    }
    let top = PathBuf::from(read(root, &["rev-parse", "--show-toplevel"])?);
    let root = top.as_path();
    std::env::set_current_dir(root).map_err(|error| format!("writer gates: {error}"))?;
    let head = read(root, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    if expected.is_some_and(|expected| *expected != head) {
        return Err(format!("writer gates: the checkout is not at {expected:?}"));
    }
    let dirty = uncommitted(root)?;
    if !dirty.is_empty() {
        return Err(format!(
            "writer gates: commit or remove what the head does not hold:\n{dirty}"
        ));
    }
    if !is_managed_repository(root) {
        println!("writer gates: not a plangraph checkout, nothing to run");
        return Ok(());
    }
    let landed = [
        "merge-base",
        "--is-ancestor",
        &head,
        "refs/remotes/origin/main",
    ];
    if capture(root, &landed)?.status.success() {
        println!("writer gates: origin/main already holds {head}");
        return Ok(());
    }
    let base = read(root, &["merge-base", "--end-of-options", base, &head])?;
    let paths: Vec<_> = read(
        root,
        &["diff", "--name-only", "-z", "--no-renames", &base, &head],
    )?
    .split_terminator('\0')
    .map(str::to_owned)
    .collect();

    let results = [
        (
            "public-scrub",
            public_scrub(root, [&base, &head], remote, rules, words, end),
        ),
        ("cargo-fmt", lint(root, &paths, "fmt", end)),
        ("clippy", lint(root, &paths, "clippy", end)),
        (
            // Holds the selection tests of the Rust inputs.
            "repository-guards",
            repository_guards::run_for(root, &paths, end),
        ),
    ];
    let count = results.len();
    let failures: Vec<_> = results
        .into_iter()
        .filter_map(|(gate, result)| {
            result
                .err()
                .map(|error| format!("writer gate {gate}: {error}"))
        })
        .collect();
    println!("writer gates: {}/{count} passed", count - failures.len());
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

/// What the worktree holds and HEAD does not: the gates read the worktree.
fn uncommitted(root: &Path) -> Result<String, String> {
    [
        &["status", "--porcelain", "--untracked-files=no"][..],
        &["ls-files", "--others", "--exclude-standard", "--", "rust"],
    ]
    .into_iter()
    .map(|args| read(root, args))
    .collect()
}

/// Scrub the committed range with the public rules and this host's private words.
fn public_scrub(
    root: &Path,
    [base, head]: [&str; 2],
    remote: Option<&str>,
    rules: Option<PathBuf>,
    words: Option<PathBuf>,
    end: Instant,
) -> Result<(), String> {
    // Only a remote this clone marks private goes without the private words.
    let private = remote.is_some_and(|remote| private_remote(root, remote).unwrap_or(false));
    let mut scrub = Command::new(python_interpreter(root, None)?);
    scrub.current_dir(root).args([
        "-E",
        "-s",
        "-B",
        "tools/split/scrub_check.py",
        ".",
        "--base",
        base,
        "--head",
        head,
        "--rules",
        "tools/split/manifest.toml",
        "--rules",
        "tools/split/scrub_ci.toml",
    ]);
    if let Some(rules) = rules {
        scrub.arg("--rules").arg(rules);
    }
    if !private {
        let words = words
            .or_else(|| default_scrub_words(std::env::home_dir().as_deref()))
            .filter(|path| std::fs::File::open(path).is_ok())
            .ok_or("the host's private word list is missing or unreadable (scrub-words.txt)")?;
        scrub.arg("--words").arg(words);
    }
    succeed(&mut scrub, OTHER_LIMIT, end)
}

/// Run the lint commands of one Cargo verb for the changed crates.
fn lint(root: &Path, paths: &[String], verb: &str, end: Instant) -> Result<(), String> {
    for argv in lint_commands(root, paths)? {
        if argv[1] == verb {
            let mut command = Command::new(&argv[0]);
            command.args(&argv[1..]).current_dir(root);
            succeed(&mut command, CARGO_LIMIT, end)?;
        }
    }
    Ok(())
}

/// Run one child under its limit and end its process group with it. The child reports its own
/// findings; a failure here names neither its arguments nor the paths they hold.
fn succeed(command: &mut Command, limit: Duration, end: Instant) -> Result<(), String> {
    let deadline = end.min(Instant::now() + limit);
    let status = host_command::stream_until(command.stdin(Stdio::null()), deadline)
        .map_err(|error| error.to_string())?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| status.to_string())
}

/// Run one bounded Git command in `root`.
fn capture(root: &Path, args: &[&str]) -> Result<Output, String> {
    host_command::capture_with_environment(publication_git(root).args(args), OTHER_LIMIT)
        .map_err(|error| format!("writer gates: git {}: {error}", args[0]))
}

/// The answer of a Git command that has to succeed.
fn read(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = capture(root, args)?;
    if !output.status.success() {
        return Err(format!(
            "writer gates: git {} failed: {}",
            args[0],
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_owned())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_child_over_its_limit_is_ended_with_its_process_group() {
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("late");
        let mut child = Command::new("sh");
        child
            .args(["-c", "(sleep 1; : > \"$0\") & wait"])
            .arg(&marker);
        let error = succeed(
            &mut child,
            Duration::from_millis(200),
            Instant::now() + GATE_LIMIT,
        )
        .unwrap_err();
        assert!(error.contains("timed out"), "{error}");
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!marker.exists());
    }
}
