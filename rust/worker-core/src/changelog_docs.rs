//! Rule D-653 over immutable revisions, shared by the policy CLI and writer tooling.
use crate::{workspace_resolver::git_command, writer_changelog, writer_docs_map};
use chrono::Local;
use regex::Regex;
use std::path::Path;
use std::sync::LazyLock;

/// A range check's diagnostics, in display order.
#[derive(Default)]
pub struct Report {
    /// Messages explaining valid exemptions used in the range.
    pub notes: Vec<String>,
    /// Violations independent of the documentation map.
    pub problems: Vec<String>,
    /// Documentation-map enforcement and validation failures.
    pub docs_errors: Vec<String>,
    /// Mapped source changes missing their required documentation.
    pub missing_docs: Vec<MissingDocs>,
    /// Documentation-map warnings before enforcement or for unmatched rules.
    pub docs_warnings: Vec<String>,
    /// Number of changed paths in the range.
    pub paths: usize,
    /// Remaining historical source paths without a mapping, after ratchet adoption.
    pub unmapped_sources: Option<usize>,
    /// Changelog entry status, as displayed by the gate.
    pub changelog: &'static str,
}

/// A missing update for one changed path and one independent mapping rule.
#[derive(Debug)]
pub struct MissingDocs {
    pub path: String,
    pub source: String,
    pub docs: Vec<String>,
}

impl std::fmt::Display for MissingDocs {
    /// Print the diagnostic shared by CI and the post-landing audit.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} matches '{}' but none of its docs ({}) are in diff",
            self.path,
            self.source,
            self.docs.join(", ")
        )
    }
}

/// Read an informational Git command without honoring replacement objects.
pub(crate) fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    git_bytes(root, args).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// The bytes of one Git command, run without inherited `GIT_*` controls or replacement objects.
pub fn git_bytes(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let verb = args.first().ok_or("git was given no arguments")?;
    let output = git_command(root)
        .arg("--no-replace-objects")
        .args(args)
        .output()
        .map_err(|error| format!("git {verb} failed: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git {verb} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

/// List changed paths without inferring renames or quoting file names.
pub(crate) fn diff(
    root: &Path,
    base: &str,
    head: &str,
    added: bool,
) -> Result<Vec<String>, String> {
    let mut args = vec!["diff", "--name-only", "--no-renames", "-z"];
    if added {
        args.push("--diff-filter=A");
    }
    args.extend([base, head, "--"]);
    Ok(path_list(&git(root, &args)?))
}

/// Split a Git NUL-delimited path list, retaining spaces and line breaks in names.
pub(crate) fn path_list(text: &str) -> Vec<String> {
    text.split_terminator('\0').map(str::to_owned).collect()
}

/// Resolve a user-supplied revision once before inspecting its contents.
pub(crate) fn resolve(root: &Path, revision: &str) -> Result<String, String> {
    git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{revision}^{{commit}}"),
        ],
    )
    .map(|sha| sha.trim().to_owned())
}

/// Find the common ancestor of two pinned Git commits.
pub(crate) fn merge_base(root: &Path, base: &str, head: &str) -> Result<String, String> {
    git(root, &["merge-base", base, head]).map(|sha| sha.trim().to_owned())
}

/// Check changelog and docs obligations across the committed merge-base-to-head range.
pub fn check(root: &Path, base: &str, head: &str, today: Option<&str>) -> Result<Report, String> {
    let today = match today {
        Some(day) => writer_docs_map::iso_date(day.trim())
            .ok_or_else(|| format!("malformed date '{day}' (want YYYY-MM-DD)"))?,
        None => Local::now().date_naive(),
    };
    let root = git(root, &["rev-parse", "--show-toplevel"]).map_err(|_| {
        "the cwd is not in a git checkout (run inside one; the gate measures the toplevel)"
            .to_owned()
    })?;
    let root = Path::new(root.trim_end_matches(['\r', '\n']));
    let base_sha = resolve(root, base).map_err(|_| format!("base {base} does not resolve"))?;
    let head_sha = resolve(root, head).map_err(|_| format!("head {head} does not resolve"))?;
    if base_sha == head_sha {
        return Err(format!(
            "base {base} is {head} itself - cannot diff against {head}"
        ));
    }
    let common = merge_base(root, &base_sha, &head_sha)
        .map_err(|_| format!("no merge-base between {base} and {head}"))?;
    let changed = diff(root, &common, &head_sha, false)?;
    let added = diff(root, &common, &head_sha, true)?;
    let mut report = Report {
        paths: changed.len(),
        ..Report::default()
    };
    writer_changelog::evaluate(root, &common, &head_sha, &changed, &added, &mut report)?;
    writer_docs_map::evaluate_range(
        root,
        &common,
        &head_sha,
        today,
        &changed,
        &added,
        &mut report,
    )?;
    Ok(report)
}

/// Split Python-compatible text line boundaries, treating CRLF as one boundary.
pub(crate) fn text_lines(text: &str) -> impl Iterator<Item = &str> {
    static BOUNDARIES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\r\n|[\n\r\x0b\x0c\x1c-\x1e\x{85}\x{2028}\x{2029}]").unwrap()
    });
    BOUNDARIES.split(text)
}
