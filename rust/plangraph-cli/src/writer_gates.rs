//! The done gates of a writer, listed once: the push hook and the native driver run this.
use crate::{ci_select::repository_guards, fast_checks::lint_commands};
use pg_worker_core::{
    git::git,
    writer_publish::{
        self, default_scrub_words, is_managed_repository, private_remote, python_interpreter,
    },
};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

const USAGE: &str = "usage: plangraph ci writer-gates [--worktree DIR] --base REV [--head SHA]";

/// Run every gate on the committed head and name each one that fails.
pub(crate) fn run(root: &Path, argv: &[String]) -> Result<(), String> {
    // A hook passes its Git variables on; they would turn every child back to its repository.
    for variable in git(root, &["rev-parse", "--local-env-vars"])
        .map_err(|error| error.to_string())?
        .lines()
    {
        std::env::remove_var(variable);
    }
    let words = std::env::var_os("PLANGRAPH_SCRUB_WORDS")
        .map(std::path::absolute)
        .transpose()
        .map_err(|error| error.to_string())?;
    let argv = match argv {
        [flag, worktree, rest @ ..] if flag == "--worktree" => {
            std::env::set_current_dir(worktree)
                .map_err(|error| format!("writer gates: {worktree}: {error}"))?;
            rest
        }
        _ => argv,
    };
    let (base, expected) = match argv {
        [flag, base] if flag == "--base" => (base, None),
        [flag, base, other, head] if flag == "--base" && other == "--head" => (base, Some(head)),
        _ => return Err(USAGE.into()),
    };
    let read = |args: &[&str]| git(root, args).map_err(|error| error.to_string());
    let head = read(&["rev-parse", "--verify", "HEAD^{commit}"])?;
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
    if git(root, &landed).is_ok() {
        println!("writer gates: origin/main already holds {head}");
        return Ok(());
    }
    let base = read(&["merge-base", "--end-of-options", base, &head])?;
    let paths: Vec<_> = read(&["diff", "--name-only", "--no-renames", &base, &head])?
        .lines()
        .map(str::to_owned)
        .collect();
    share_cargo_target(root)?;

    let results = [
        ("public-scrub", public_scrub(root, &base, &head, words)),
        ("cargo-fmt", lint(root, &paths, "fmt")),
        ("clippy", lint(root, &paths, "clippy")),
        (
            // Holds the selection tests of the Rust inputs.
            "repository-guards",
            repository_guards::run(root, &["--base", &base, "--head", &head].map(String::from)),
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

/// What the worktree holds and HEAD does not. The gates read the worktree, and it is compared
/// through an index of its own: a hook's checkout lags an inherited index variable.
fn uncommitted(root: &Path) -> Result<String, String> {
    let index = tempfile::tempdir().map_err(|error| error.to_string())?;
    std::env::set_var("GIT_INDEX_FILE", index.path().join("index"));
    let dirty = [
        &["read-tree", "HEAD"][..],
        &["status", "--porcelain", "--untracked-files=no"],
        &["ls-files", "--others", "--exclude-standard", "--", "rust"],
    ]
    .into_iter()
    .map(|args| git(root, args).map_err(|error| error.to_string()))
    .collect::<Result<String, _>>();
    std::env::remove_var("GIT_INDEX_FILE");
    dirty
}

/// A hook runs in a throwaway checkout: build in the host's shared target, not inside it.
fn share_cargo_target(root: &Path) -> Result<(), String> {
    if std::env::var_os("CARGO_TARGET_DIR").is_some() {
        return Ok(());
    }
    let mut leased = Command::new("cargo");
    // The lease lives until this process ends.
    std::mem::forget(writer_publish::policy_lease(root, &mut leased)?);
    for (key, value) in leased.get_envs() {
        if let Some(value) = value {
            std::env::set_var(key, value);
        }
    }
    Ok(())
}

/// Scrub the committed range with the public rules and this host's private words.
fn public_scrub(root: &Path, base: &str, head: &str, words: Option<PathBuf>) -> Result<(), String> {
    let private = private_remote(root, "origin")?;
    let words = words.or_else(|| default_scrub_words(std::env::home_dir().as_deref()));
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
    if let Some(rules) = std::env::var_os("PLANGRAPH_SCRUB_RULES").filter(|path| !path.is_empty()) {
        scrub.arg("--rules").arg(rules);
    }
    if !private {
        let words = words
            .filter(|path| std::fs::File::open(path).is_ok())
            .ok_or("the host's private word list is missing or unreadable (scrub-words.txt)")?;
        scrub.arg("--words").arg(words);
    }
    succeed(&mut scrub)
}

/// Run the lint commands of one Cargo verb for the changed crates.
fn lint(root: &Path, paths: &[String], verb: &str) -> Result<(), String> {
    for argv in lint_commands(root, paths)? {
        if argv[1] == verb {
            succeed(Command::new(&argv[0]).args(&argv[1..]).current_dir(root))?;
        }
    }
    Ok(())
}

/// The child reports its own findings; a failure names the command.
fn succeed(command: &mut Command) -> Result<(), String> {
    let status = command.status().map_err(|error| error.to_string())?;
    if status.success() {
        return Ok(());
    }
    let program = Path::new(command.get_program()).file_name();
    let argv: Vec<_> = program
        .into_iter()
        .chain(command.get_args())
        .map(|part| part.to_string_lossy())
        .collect();
    Err(format!("{status}: {}", argv.join(" ")))
}
