//! Check surviving source additions once the comparison base contains the policy.
use super::{blocked_language, git, matches, BlockedLanguage};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

mod port_invocation;
use tree_sitter::Parser;

const INSTALL_PATH: &str = "rust/pg-policy/src/line_policy.rs";
pub(super) const PYTHON_FREEZE: &str = "Python lines are frozen (D-7207).";
static ADDED_HUNK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@").unwrap());

#[derive(Clone, Copy)]
enum Diff<'a> {
    Net { base: &'a str, head: &'a str },
    Commit { commit: &'a str, parents: usize },
}

struct Edit<'a> {
    path: &'a str,
    language: BlockedLanguage,
    added: Option<u64>,
    deleted: Option<u64>,
}

impl Edit<'_> {
    /// Python has a separate rule for declared ports and operator trailers.
    fn python(&self) -> bool {
        matches!(self.language, BlockedLanguage::Python)
    }
}

/// Compare endpoints or inspect a commit's own contribution, including merge resolutions.
fn diff(comparison: Diff<'_>, format: &str, paths: &[&str]) -> Result<String, String> {
    let net = matches!(comparison, Diff::Net { .. });
    let mut args = vec![
        if net { "diff" } else { "show" },
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--no-renames",
        format,
    ];
    if format == "--numstat" {
        args.push("-z");
    } else {
        args.extend(["--text", "--unified=0"]);
    }
    match comparison {
        Diff::Net { base, head } => args.extend([base, head]),
        Diff::Commit { commit, parents } => {
            args.push("--format=");
            if parents == 2 {
                args.push("--remerge-diff");
            } else if parents > 2 {
                args.push("--diff-merges=first-parent");
            }
            args.push(commit);
        }
    }
    args.push("--");
    args.extend(paths);
    if format == "--numstat" {
        git(&args)
    } else {
        Ok(String::from_utf8_lossy(&super::git_output(&args)?).into_owned())
    }
}

/// Read machine-delimited numstat records, preserving tabs and newlines in paths.
fn edits<'a>(stats: &'a str, commit: &str) -> Result<Vec<Edit<'a>>, String> {
    let mut edits = Vec::new();
    let count = |field: &str| -> Result<Option<u64>, String> {
        if field == "-" {
            return Ok(None);
        }
        field
            .parse()
            .map(Some)
            .map_err(|_| "bad numstat count".into())
    };
    for row in stats.split_terminator('\0') {
        let mut fields = row.splitn(3, '\t');
        let (Some(added), Some(deleted), Some(path)) =
            (fields.next(), fields.next(), fields.next())
        else {
            return Err("malformed numstat record".into());
        };
        if let Some(language) = blocked_language(path, commit) {
            edits.push(Edit {
                path,
                language,
                added: count(added)?,
                deleted: count(deleted)?,
            });
        }
    }
    Ok(edits)
}

/// Numstat shows '-' even when a binary path has been deleted.
fn binary_deletion(edit: &Edit<'_>, head: &str) -> Result<bool, String> {
    Ok(edit.added.is_none()
        && git(&[
            "ls-tree",
            "--name-only",
            head,
            "--",
            &format!(":(literal){}", edit.path),
        ])?
        .is_empty())
}

/// Parse the single handoff and its optional input and output transport.
fn rust_call(line: &str, capability: &str) -> bool {
    let line = line.trim();
    if line.contains(['\r', '\n'])
        || !capability
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return false;
    }
    let mut parser = Parser::new();
    if parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .is_err()
    {
        return false;
    }
    let source = if line.ends_with(':') {
        format!("{line} pass")
    } else {
        line.to_owned()
    };
    parser.parse(&source, None).is_some_and(|tree| {
        port_invocation::validate(tree.root_node(), &source, line, capability).is_some()
    })
}

/// The planned fleet and Windows installer handoffs are single authorized Rust calls.
#[test]
fn fleet_and_watchdog_bridges_pass_the_port_invocation_policy() {
    for (call, capability) in [
        (
            r#"subprocess.run(["plangraph", "genconfig", args.verb, "--registry", args.registry], check=True, timeout=30)"#,
            "genconfig",
        ),
        (
            r#"return json.loads(__import__("subprocess").run(["plangraph", "genconfig", ("check", "write")[write], "--directory", directory or "", "--registry", "-", "--status-json"], input=json.dumps(registry, default=str), capture_output=True, text=True, check=True, timeout=30).stdout)"#,
            "genconfig",
        ),
        (
            r#"subprocess.run(["plangraph", "windows-watchdog-install", root, python, destination, ("enabled", "disabled")[disabled]], check=True, timeout=60)"#,
            "windows-watchdog-install",
        ),
    ] {
        assert!(rust_call(call, capability), "{call}");
    }
}

/// Verify a port removes Python and contributes exactly one Rust invocation.
fn port(
    commit: &str,
    parents: usize,
    edits: &[Edit<'_>],
    capability: &str,
) -> Result<bool, String> {
    let mut added = 0_u64;
    let mut deleted = 0_u64;
    let mut changed = None;
    for edit in edits.iter().filter(|edit| edit.python()) {
        if binary_deletion(edit, commit)? {
            continue;
        }
        let (Some(a), Some(d)) = (edit.added, edit.deleted) else {
            return Ok(false);
        };
        added = added.saturating_add(a);
        deleted = deleted.saturating_add(d);
        if a > 0 {
            changed = Some(edit.path);
        }
    }
    let Some(path) = changed.filter(|_| added == 1 && deleted >= added) else {
        return Ok(false);
    };
    let patch = diff(
        Diff::Commit { commit, parents },
        "--patch",
        &[&format!(":(literal){path}")],
    )?;
    let mut additions = patch
        .lines()
        .skip_while(|line| !line.starts_with("@@ "))
        .filter_map(|line| line.strip_prefix('+'));
    Ok(additions
        .next()
        .is_some_and(|line| rust_call(line, capability))
        && additions.next().is_none())
}

/// Evaluate operator approvals and port declarations carried by this exact commit.
fn python_authorized(commit: &str, parents: usize, operators: &[&str]) -> Result<bool, String> {
    let values = git(&[
        "show",
        "-s",
        "--format=%(trailers:key=Python-Edit,valueonly,unfold)",
        commit,
    ])?;
    for value in values.lines() {
        let Some((authority, reason)) = value.trim().split_once(' ') else {
            continue;
        };
        let reason = reason.trim();
        if !reason.is_empty() && operators.contains(&authority) {
            return Ok(true);
        }
        if authority == "port" && !reason.is_empty() && !reason.contains(char::is_whitespace) {
            let stats = diff(Diff::Commit { commit, parents }, "--numstat", &[])?;
            if port(commit, parents, &edits(&stats, commit)?, reason)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Attribute the net added Python lines to the commits that supplied them.
fn python_origins(
    base: &str,
    head: &str,
    edit: &Edit<'_>,
    commits: &HashMap<&str, usize>,
) -> Result<HashSet<String>, String> {
    let pathspec = format!(":(literal){}", edit.path);
    let patch = diff(Diff::Net { base, head }, "--patch", &[&pathspec])?;
    let mut ranges = Vec::new();
    for hunk in patch.lines().filter_map(|line| ADDED_HUNK.captures(line)) {
        let start: u64 = hunk[1].parse().map_err(|_| "invalid Python diff line")?;
        let count: u64 = hunk
            .get(2)
            .map_or("1", |count| count.as_str())
            .parse()
            .map_err(|_| "invalid Python diff line count")?;
        if count > 0 {
            ranges.push(format!("{start},+{count}"));
        }
    }
    if ranges.is_empty() {
        if edit.added.is_none() {
            return Ok(HashSet::new());
        }
        return Err(format!("missing added Python lines for {}", edit.path));
    }
    let revisions = format!("{base}..{head}");
    let blame = |ranges: &[String], follow: bool| {
        let mut args = vec!["blame", "--incremental", "--ignore-revs-file", ""];
        if !follow {
            args.push("--no-follow");
        }
        for range in ranges {
            args.extend(["-L", range]);
        }
        args.extend([&revisions, "--", edit.path]);
        git(&args)
    };
    let history = blame(&ranges, true)?;
    let mut origins = HashSet::new();
    let mut boundary = Vec::new();
    for (commit, range) in blame_origins(&history) {
        if commits.contains_key(commit) {
            origins.insert(commit.to_owned());
        } else {
            boundary.push(range);
        }
    }
    // A carried pre-base line still needs authority for its addition at the new path.
    // Keep in-range origins from followed blame so an approved rename cannot cover an earlier edit.
    if !boundary.is_empty() {
        let path_history = blame(&boundary, false)?;
        origins.extend(blame_origins(&path_history).map(|(commit, _)| commit.to_owned()));
    }
    Ok(origins)
}

/// Read the origin and destination range in each incremental blame header.
fn blame_origins(output: &str) -> impl Iterator<Item = (&str, String)> {
    output.lines().filter_map(|line| {
        let mut fields = line.split_whitespace();
        let commit = fields.next()?;
        if !matches!(commit.len(), 40 | 64) || !commit.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return None;
        }
        let start = fields.nth(1)?;
        let count = fields.next()?;
        Some((commit, format!("{start},+{count}")))
    })
}

/// Reject surviving additions and check Python authorizations on their originating commits.
pub(super) fn check(
    base: &str,
    head: &str,
    operators: &[&str],
    operator_patterns: &[&str],
) -> Result<Vec<String>, String> {
    if git(&["ls-tree", "--name-only", base, "--", INSTALL_PATH])?.is_empty() {
        return Ok(Vec::new());
    }
    let stats = diff(Diff::Net { base, head }, "--numstat", &[])?;
    let edits = edits(&stats, head)?;
    let commits = if edits
        .iter()
        .any(|edit| edit.python() && edit.added != Some(0))
    {
        git(&["rev-list", "--parents", &format!("{base}..{head}")])?
    } else {
        String::new()
    };
    let parents: HashMap<_, _> = commits
        .lines()
        .filter_map(|row| row.split_once(' '))
        .map(|(commit, parents)| (commit, parents.split_whitespace().count()))
        .collect();
    let mut approvals = HashMap::new();
    let mut errors = Vec::new();
    for edit in edits {
        if edit.added == Some(0) || binary_deletion(&edit, head)? {
            continue;
        }
        if edit.python() {
            let origins = python_origins(base, head, &edit, &parents)?;
            let mut authorized = edit.added.is_none() || !origins.is_empty();
            for commit in origins {
                let approved = match approvals.get(&commit) {
                    Some(&approved) => approved,
                    None => {
                        let approved = match parents.get(commit.as_str()) {
                            Some(&parents) => python_authorized(&commit, parents, operators)?,
                            None => false,
                        };
                        approvals.insert(commit, approved);
                        approved
                    }
                };
                authorized &= approved;
            }
            if !authorized {
                errors.push(format!(
                    "FAIL {} in {head}: {PYTHON_FREEZE} Port the capability and its tests to Rust, switch callers, and delete the Python implementation and its tests. A single Rust invocation replacing deleted Python requires Python-Edit: port <capability>. Any other Python addition requires a base OPERATOR decision in Python-Edit.",
                    edit.path
                ));
            }
        } else if !matches!((edit.added, edit.deleted), (Some(a), Some(d)) if d > a)
            && !operator_patterns
                .iter()
                .any(|pattern| matches(edit.path, pattern))
        {
            errors.push(format!(
                "FAIL {} in {head}: new code must be Rust (D-4691). Remove more lines than this edit adds or use a base OPERATOR allowlist decision.",
                edit.path
            ));
        }
    }
    Ok(errors)
}
