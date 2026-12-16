//! Check changed lines per commit once the comparison base contains the policy.
use super::{
    blob, blocked, blocked_language, enter_repository_root, git, keeper_collection, matches,
    python_ports, test_sources, BlockedLanguage, BLOCKED,
};
use regex::Regex;
use std::{collections::HashMap, env, path::Path};

mod port_invocation;
use tree_sitter::Parser;

const ALLOWLIST: &str = "tools/new_code_allowlist.txt";
const INDEX: &str = "tools/new_code_decisions_index.txt";

const INSTALL_PATH: &str = "rust/pg-policy/src/line_policy.rs";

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

/// Compare ordinary commits to their parent and two-parent merges to Git's automatic merge.
fn diff(commit: &str, parents: usize, format: &str, paths: &[&str]) -> Result<String, String> {
    let mut args = vec![
        "show",
        "--format=",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--no-renames",
        format,
    ];
    if parents == 2 {
        args.push("--remerge-diff");
    } else if parents > 2 {
        args.push("--diff-merges=first-parent");
    }
    if format == "--numstat" {
        args.push("-z");
    } else {
        args.push("--unified=0");
    }
    args.extend([commit, "--"]);
    args.extend(paths);
    git(&args)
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
    let patch = diff(commit, parents, "--patch", &[&format!(":(literal){path}")])?;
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
fn python_authorized(
    commit: &str,
    parents: usize,
    edits: &[Edit<'_>],
    operators: &[&str],
) -> Result<bool, String> {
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
        if authority == "port"
            && !reason.is_empty()
            && !reason.contains(char::is_whitespace)
            && port(commit, parents, edits, reason)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Reject newly added lines in blocked source, using only approvals from the selected base.
pub(super) fn check(
    base: &str,
    head: &str,
    operators: &[&str],
    operator_patterns: &[&str],
) -> Result<Vec<String>, String> {
    if git(&["ls-tree", "--name-only", base, "--", INSTALL_PATH])?.is_empty() {
        return Ok(Vec::new());
    }
    let range = format!("{base}..{head}");
    let mut errors = Vec::new();
    for row in git(&["rev-list", "--reverse", "--topo-order", "--parents", &range])?.lines() {
        let mut words = row.split_whitespace();
        let commit = words.next().ok_or("missing revision in checked history")?;
        let parents = words.count();
        let stats = diff(commit, parents, "--numstat", &[])?;
        let mut edits = edits(&stats, commit)?;
        for edit in &mut edits {
            // Numstat writes "-" for both counts on binary paths, including deletions.
            if edit.added.is_none()
                && git(&[
                    "ls-tree",
                    "--name-only",
                    commit,
                    "--",
                    &format!(":(literal){}", edit.path),
                ])?
                .is_empty()
            {
                edit.added = Some(0);
                edit.deleted = Some(0);
            }
        }
        let python_added = edits
            .iter()
            .any(|edit| edit.python() && edit.added != Some(0));
        let approved = python_added && python_authorized(commit, parents, &edits, operators)?;
        for edit in edits {
            if edit.added == Some(0) {
                continue;
            }
            if edit.python() {
                if !approved {
                    errors.push(format!(
                        "FAIL {} in {commit}: Python lines are frozen (D-7207). Port the change to Rust or cite a base OPERATOR decision in Python-Edit.",
                        edit.path
                    ));
                }
            } else if !matches!((edit.added, edit.deleted), (Some(a), Some(d)) if d > a)
                && !operator_patterns
                    .iter()
                    .any(|pattern| matches(edit.path, pattern))
            {
                errors.push(format!(
                    "FAIL {} in {commit}: new code must be Rust (D-4691). Remove more lines than this edit adds or use a base OPERATOR allowlist decision.",
                    edit.path
                ));
            }
        }
    }
    Ok(errors)
}

fn entries(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines()
        .enumerate()
        .map(|(n, s)| (n + 1, s.trim()))
        .filter(|(_, s)| !s.is_empty() && !s.starts_with('#'))
}

/// Check language policy over the caller's range using the base's operator index.
pub(super) fn run(args: &[String]) -> Result<Vec<String>, String> {
    if args.first().is_some_and(|arg| arg == "--test-sources") {
        let root = args.get(1).map_or(".", String::as_str);
        return test_sources::check(Path::new(root));
    }
    // Native writers provide the admitted base through the wrapper's Class-Search pin.
    // An explicit language-policy base still controls CI and direct invocations.
    let mut base = env::var("NEWCODE_BASE")
        .or_else(|_| env::var("CLASS_SEARCH_BASE"))
        .unwrap_or_else(|_| "origin/main".into());
    let mut head = String::from("HEAD");
    let mut args = args.iter().cloned();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--base" => base = args.next().ok_or("--base needs a revision")?,
            "--head" => head = args.next().ok_or("--head needs a revision")?,
            "-h" | "--help" => {
                println!("check-new-code-lang [--base REV] [--head REV]");
                return Ok(vec![]);
            }
            _ => return Err(format!("unknown argument {arg}")),
        }
    }
    enter_repository_root()?;
    let base = git(&["rev-parse", "--verify", &format!("{base}^{{commit}}")])?;
    let head = git(&["rev-parse", "--verify", &format!("{head}^{{commit}}")])?;
    let (base, head) = (base.trim(), head.trim());
    if base == head {
        return Err("base is HEAD itself".into());
    }
    let old = git(&["merge-base", base, head])?;
    let old = old.trim();
    let text = blob(head, ALLOWLIST)?;
    let prior = blob(old, ALLOWLIST).unwrap_or_default();
    let mut counts = HashMap::<&str, usize>::new();
    for (_, entry) in entries(&prior) {
        *counts.entry(entry).or_default() += 1;
    }
    // A PR cannot invent its own operator decision: the index comes from base.
    let index = blob(old, INDEX).unwrap_or_default();
    let operators: Vec<_> = entries(&index)
        .filter_map(|(_, line)| {
            let (id, authority) = line.split_once('|')?;
            (authority.trim() == "OPERATOR" && !["D-5840", "D-5830"].contains(&id.trim()))
                .then_some(id.trim())
        })
        .collect();
    let did = Regex::new(r"\bD-[0-9]+\b").unwrap();
    let mut allowed = Vec::new();
    let mut operator_patterns = Vec::new();
    let mut errors = Vec::new();
    for (number, entry) in entries(&text) {
        let Some((pattern, reason)) = entry
            .split_once('|')
            .filter(|(p, r)| !p.trim().is_empty() && !r.trim().is_empty())
        else {
            errors.push(format!("{ALLOWLIST}:{number}: entry needs a glob | reason"));
            continue;
        };
        let approved = did
            .find_iter(reason)
            .any(|m| operators.contains(&m.as_str()));
        if approved {
            operator_patterns.push(pattern.trim());
        }
        let count = counts.entry(entry).or_default();
        if *count > 0 {
            *count -= 1;
        } else if !approved {
            errors.push(format!("{ALLOWLIST}:{number}: added entry needs an OPERATOR D-id from base {INDEX}; D-5840 and D-5830 do not count"));
        }
        allowed.push(pattern.trim());
    }
    let changes = git(&[
        "diff",
        "--find-renames",
        "--find-copies",
        "--find-copies-harder",
        "--diff-filter=ARC",
        "--name-status",
        "-z",
        &format!("{old}..{head}"),
        "--",
    ])?;
    let mut fields = changes.trim_end_matches('\0').split('\0');
    while let Some(status) = fields.next().filter(|s| !s.is_empty()) {
        let original = fields.next().ok_or("malformed diff")?;
        let path = if status.starts_with(['R', 'C']) {
            fields.next().ok_or("malformed rename")?
        } else {
            original
        };
        if status.starts_with('R') && blocked(original, old) {
            continue;
        }
        if blocked(path, head) && !allowed.iter().any(|g| matches(path, g)) {
            errors.push(format!("FAIL {path}: new code must be Rust (D-4691); blocked suffixes: {}; Python/shell/Node shebangs are also blocked", BLOCKED.join(", ")));
        }
    }
    errors.extend(check(old, head, &operators, &operator_patterns)?);
    errors.extend(pg_worker_core::retired::regressions(
        Path::new("."),
        old,
        head,
    )?);
    errors.extend(keeper_collection::regressions(Path::new("."), old, head)?);
    errors.extend(python_ports::check(old, head)?);
    errors.extend(super::known_plan_item_keys::check_configured(base, head)?);
    Ok(errors)
}
