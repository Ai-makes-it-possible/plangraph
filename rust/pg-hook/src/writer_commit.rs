//! Cheap writer gates against the index and its proposed commit message.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

pub const ITEMS: &str = "PG_WRITER_PLAN_ITEMS";
const LANGUAGE_BASE: &str = "PG_WRITER_LANGUAGE_BASE";
const LANGUAGE_REFUSAL: &str = "PG_WRITER_LANGUAGE_REFUSAL";

/// Check staged whitespace without printing added source lines.
pub fn staged_whitespace() -> Result<(), String> {
    let tree = git(&["write-tree"])?;
    whitespace(&tree)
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
        .filter_map(|trailer| {
            let (name, item) = trailer.split_once(':')?;
            name.eq_ignore_ascii_case("Plan-Item")
                .then_some(item.trim())
        })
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
    let mut child = Command::new("git")
        .args(["commit-tree", &tree, "-p", &base, "--no-gpg-sign"])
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
    let head = std::str::from_utf8(&out.stdout)
        .map_err(|e| e.to_string())?
        .trim();
    check_language(head)?;
    python(root, gate, ["check", "--base", &base, "--head", head])?;
    let docs = root.join("tools/check_changelog_docs.py");
    if docs.is_file() || root.join(".docs-map").exists() {
        python(root, &docs, ["--base", &base, "--head", head])?;
    }
    if let Some(words) = std::env::var_os("PLANGRAPH_SCRUB_WORDS") {
        let path = root.join("tools/preflight_private_scrub.py");
        let words = words.to_str().ok_or("invalid private-word path")?;
        python(
            root,
            &path,
            ["--base", &base, "--head", head, "--words", words],
        )?;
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
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().into())
}
