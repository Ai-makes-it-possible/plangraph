//! Cheap writer gates against the index and its proposed commit message.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use pg_worker_core::git::GitError;

pub const ITEMS: &str = "PG_WRITER_PLAN_ITEMS";
const LANGUAGE_BASE: &str = "PG_WRITER_LANGUAGE_BASE";
const LANGUAGE_REFUSAL: &str = "PG_WRITER_LANGUAGE_REFUSAL";

/// Check staged whitespace without printing added source lines.
pub fn staged_whitespace() -> Result<(), String> {
    let tree = git(&["write-tree"])?;
    whitespace(&tree)
}

/// Scan the Git index with the configured site list when committing in a public checkout.
pub fn staged_public_scrub() -> Result<(), String> {
    let root = git(&["rev-parse", "--show-toplevel"])?;
    let root = Path::new(&root);
    if !root.join("tools/preflight_private_scrub.py").is_file() {
        return Ok(());
    }
    let words = match std::env::var_os("PLANGRAPH_SCRUB_WORDS") {
        Some(path) => path.into(),
        None => {
            let Some(path) = pg_worker_core::writer_publish::default_scrub_words(
                std::env::home_dir().as_deref(),
            ) else {
                return Ok(());
            };
            if !path
                .try_exists()
                .map_err(|_| "cannot inspect private word list")?
            {
                return Ok(());
            }
            path
        }
    };
    let tree = git(&["write-tree"])?;
    let parent = git(&["rev-parse", "--verify", "HEAD"]).ok();
    let base = match &parent {
        Some(commit) => commit.clone(),
        None => git(&["mktree"])?,
    };
    let head = staged_tip(&tree, parent.as_deref(), b"pre-commit scrub\n")?;
    public_scrub(root, &base, &head, &words)
}

/// Run the shared public scrub against a proposed commit.
fn public_scrub(root: &Path, base: &str, head: &str, words: &Path) -> Result<(), String> {
    let words = words.to_str().ok_or("invalid private-word path")?;
    if words.is_empty() {
        return Err("missing private-word path".into());
    }
    python(
        root,
        &root.join("tools/preflight_private_scrub.py"),
        ["--base", base, "--head", head, "--words", words],
    )
}

/// Check the index using the whitespace attributes in the staged tree.
fn whitespace(tree: &str) -> Result<(), String> {
    let out = Command::new("git")
        .arg(format!("--attr-source={tree}"))
        .args(["diff", "--cached", "--check"])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines().filter(|line| !line.starts_with('+')) {
        eprintln!("{line}");
    }
    eprint!("{}", String::from_utf8_lossy(&out.stderr));
    Err("diff-check failed".into())
}

/// Apply the allowed item set and the existing range validators to the proposed commit.
pub fn check(
    root: &Path,
    gate: &Path,
    message: &[u8],
    trailers: &[String],
    allowed: &str,
) -> Result<(), String> {
    let tree = git(&["write-tree"])?;
    whitespace(&tree)?;
    let assigned: Vec<String> = serde_json::from_str(allowed).map_err(|e| e.to_string())?;
    let items = trailers
        .iter()
        .filter_map(|trailer| pg_worker_core::writer_publish::plan_item_trailer(trailer))
        .map(|(_, item)| item)
        .collect::<Vec<_>>();
    if !assigned.is_empty() && items.is_empty() {
        return Err("missing Plan-Item trailer".into());
    }
    for item in items {
        if !assigned.iter().any(|key| key == item) {
            return Err(format!("Plan-Item outside writer brief: {item}"));
        }
    }
    let base = git(&["rev-parse", "HEAD"])?;
    let head = staged_tip(&tree, Some(&base), message)?;
    check_language(&head)?;
    python(root, gate, ["check", "--base", &base, "--head", &head])?;
    if uses_docs_policy(Some(&base), &head)? {
        check_docs(root, &base, &head, true)?;
    }
    if let Some(words) = std::env::var_os("PLANGRAPH_SCRUB_WORDS") {
        public_scrub(root, &base, &head, Path::new(&words))?;
    }
    if !git(&[
        "diff",
        "--cached",
        "--name-only",
        "--diff-filter=ACM",
        "--",
        "*.rs",
    ])?
    .is_empty()
    {
        format_index(root)?;
    }
    if let Some(path) = std::env::var_os(LANGUAGE_REFUSAL) {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("clear writer language refusal: {error}")),
        }
    }
    Ok(())
}

/// Apply CI's documentation map to the index even without a native writer brief.
pub fn check_staged_docs(root: &Path) -> Result<(), String> {
    let tree = git(&["write-tree"])?;
    let base = match pg_worker_core::git::git(root, &["rev-parse", "--verify", "--quiet", "HEAD"]) {
        Ok(head) => Some(head),
        Err(GitError::Failed { code: Some(1), .. }) => None,
        Err(error) => return Err(error.to_string()),
    };
    if !uses_docs_policy(base.as_deref(), &tree)? {
        return Ok(());
    }
    let base = match base {
        Some(base) => base,
        None => staged_tip(&git(&["mktree"])?, None, b"empty docs-map base\n")?,
    };
    let head = staged_tip(&tree, Some(&base), b"staged docs-map check\n")?;
    check_docs(root, &base, &head, false)
}

/// Detect documentation policy at either endpoint, including staged policy removals.
fn uses_docs_policy(base: Option<&str>, head: &str) -> Result<bool, String> {
    let docs_inputs = |revision| {
        git(&[
            "ls-tree",
            "-z",
            "--name-only",
            revision,
            "--",
            "tools/check_changelog_docs.py",
            ".docs-map",
            "docs-map.d",
        ])
    };
    if !docs_inputs(head)?.is_empty() {
        return Ok(true);
    }
    base.map_or(Ok(false), |base| {
        docs_inputs(base).map(|paths| !paths.is_empty())
    })
}

/// Validate documentation and optionally the writer's changelog using the CI range evaluator.
fn check_docs(root: &Path, base: &str, head: &str, require_changelog: bool) -> Result<(), String> {
    let report = pg_worker_core::changelog_docs::check(root, base, head, None)?;
    for warning in &report.docs_warnings {
        eprintln!("warning: {warning}");
    }
    let problems = report
        .problems
        .iter()
        .filter(|_| require_changelog)
        .chain(&report.docs_errors)
        .map(String::as_str)
        .collect::<Vec<_>>();
    if !problems.is_empty() {
        return Err(format!("check-changelog-docs: {}", problems.join("; ")));
    }
    Ok(())
}

/// Apply the native supervisor's pinned language policy and return its refusal to Git.
fn check_language(head: &str) -> Result<(), String> {
    let Some(base) = std::env::var_os(LANGUAGE_BASE) else {
        return Ok(());
    };
    let base = base.to_str().ok_or("invalid writer language base")?;
    let errors = pg_policy::check_writer_commit(base, head)
        .map_err(|error| format!("check-new-code-lang: {error}"))?;
    if errors.is_empty() {
        return Ok(());
    }
    let refusal = errors.join("\n");
    if refusal.contains(pg_policy::PYTHON_FREEZE) {
        if let Some(path) = std::env::var_os(LANGUAGE_REFUSAL) {
            if let Err(error) = record_language_refusal(Path::new(&path), &refusal) {
                return Err(format!(
                    "{refusal}\nrecord writer language refusal: {error}"
                ));
            }
        }
    }
    Err(refusal)
}

/// Publish the refusal atomically for the supervisor that owns the active writer turn.
fn record_language_refusal(path: &Path, refusal: &str) -> Result<(), Box<dyn std::error::Error>> {
    let parent = path
        .parent()
        .ok_or("writer language refusal path has no parent")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut temp, refusal)?;
    temp.persist(path)?;
    Ok(())
}

/// Leave the latest rejecting hook's words for the supervisor, or clear them on commit-msg success.
pub fn record_hook_result(refusal: Option<&str>) -> std::io::Result<()> {
    let Some(path) = std::env::var_os(pg_worker_core::writer_publish::COMMIT_REFUSAL) else {
        return Ok(());
    };
    let path = Path::new(&path);
    if let Some(refusal) = refusal {
        let refusal = pg_worker_core::redact::redact(refusal);
        pg_worker_core::run::record_io::atomic_write_private(path, &serde_json::to_vec(&refusal)?)
    } else {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
}

/// Give the range validators an unreferenced commit containing the index.
fn staged_tip(tree: &str, parent: Option<&str>, message: &[u8]) -> Result<String, String> {
    let mut git = Command::new("git");
    git.args(["commit-tree", tree, "--no-gpg-sign"]);
    if let Some(parent) = parent {
        git.args(["-p", parent]);
    }
    let mut child = git
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    child
        .stdin
        .take()
        .ok_or("missing commit-tree stdin")?
        .write_all(message)
        .map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("cannot inspect staged commit".into());
    }
    Ok(std::str::from_utf8(&out.stdout)
        .map_err(|e| e.to_string())?
        .trim()
        .to_owned())
}

/// Run the workspace formatter on index contents in a private temporary directory.
fn format_index(root: &Path) -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let prefix = format!("{}/", dir.path().display());
    git(&["checkout-index", "--all", "--prefix", &prefix])?;
    let manifest = ["rust/Cargo.toml", "Cargo.toml"]
        .into_iter()
        .map(|name| dir.path().join(name))
        .find(|path| path.is_file());
    if let Some(manifest) = manifest {
        let status = Command::new("cargo")
            .current_dir(root)
            .args(["fmt", "--check", "--manifest-path"])
            .arg(manifest)
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err("cargo fmt --check failed".into());
        }
    }
    Ok(())
}

/// Run a shared validator in the pushed repository, preserving its diagnostics.
fn python<'a>(
    root: &Path,
    path: &Path,
    args: impl IntoIterator<Item = &'a str>,
) -> Result<(), String> {
    let status = Command::new("python3")
        .arg(path)
        .args(args)
        .current_dir(root)
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "{} refused the staged commit",
            path.file_name().unwrap_or_default().to_string_lossy()
        ))
    }
}

/// Obtain the exact index or revision value while keeping Git errors on stderr.
fn git(args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().into())
}
