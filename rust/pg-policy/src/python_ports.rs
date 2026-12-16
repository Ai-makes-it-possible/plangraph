//! Verify declared Python retirements against the batch tip and list known leftovers.

use super::{blob, blocked_language, enter_repository_root, git, BlockedLanguage};
use pg_worker_core::git::{git_bytes, GitError};
use std::collections::BTreeSet;
use std::path::Path;

const MARKER: &str = "rust/pg-policy/src/python_ports.rs";
const INVENTORY: &str = "rust/pg-policy/python-port-inventory.tsv";
const TRAILERS: &str =
    "--format=%(trailers:key=Ported-From,key=Ported-Test,key=Port-Caller,key=Python-Edit,only,unfold)";

/// List paths at a committed tree without relying on the working tree.
fn paths(rev: &str) -> Result<BTreeSet<String>, String> {
    Ok(git(&["ls-tree", "-rz", "--name-only", rev])?
        .split_terminator('\0')
        .map(str::to_owned)
        .collect())
}

/// Check whether the prior tree already carries this policy.
fn active(rev: &str) -> Result<bool, String> {
    Ok(!git(&["ls-tree", "--name-only", rev, "--", MARKER])?.is_empty())
}

/// Infer the regular test names and locate absolute and same-package Python imports.
fn references(rev: &str, path: &str) -> Result<BTreeSet<String>, String> {
    let module = path
        .strip_prefix("src/")
        .unwrap_or(path)
        .trim_end_matches(".py")
        .replace('/', ".");
    let module = module.strip_suffix(".__init__").unwrap_or(&module);
    let (package, name) = module.rsplit_once('.').unwrap_or(("", module));
    let qualified = regex::escape(module);
    let name = regex::escape(name);
    let mut absolute = format!(
        r"^[[:space:]]*(from|import)[[:space:]]+{qualified}([[:space:],;.]|$)|^[[:space:]]*import[[:space:]]+[^#]+,[[:space:]]*{qualified}([[:space:],;.]|$)"
    );
    if !package.is_empty() {
        let package = regex::escape(package);
        absolute.push_str(&format!(
            r"|^[[:space:]]*from[[:space:]]+{package}[[:space:]]+import[[:space:]]+.*\b{name}\b"
        ));
    }
    let relative = format!(
        r"^[[:space:]]*from[[:space:]]+\.[[:space:]]+import[[:space:]]+.*\b{name}\b|^[[:space:]]*from[[:space:]]+\.?{name}[[:space:]]+import\b|^[[:space:]]*import[[:space:]]+{name}([[:space:],;.]|$)"
    );
    let pattern = format!("{absolute}|{relative}");
    let absolute = regex::Regex::new(&format!("(?m){absolute}")).map_err(|err| err.to_string())?;
    let result = git_bytes(
        Path::new("."),
        &[
            "grep", "-z", "-l", "-I", "-E", "-e", &pattern, rev, "--", "*.py",
        ],
    );
    let candidates = match result {
        Ok(out) => String::from_utf8(out).map_err(|err| err.to_string())?,
        Err(GitError::Failed {
            code: Some(1),
            stderr,
            ..
        }) if stderr.is_empty() => String::new(),
        Err(err) => return Err(err.to_string()),
    };
    let mut found = BTreeSet::new();
    for candidate in candidates.split_terminator('\0') {
        let candidate = candidate
            .strip_prefix(&format!("{rev}:"))
            .ok_or("malformed Python reference path")?;
        if candidate == path {
            continue;
        }
        // A sibling import identifies this module only within its own package.
        if Path::new(candidate).parent() != Path::new(path).parent()
            && !absolute.is_match(&blob(rev, candidate)?)
        {
            continue;
        }
        found.insert(candidate.to_owned());
    }
    Ok(found)
}

/// Identify Python test support and conventional pytest files.
fn test_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.ends_with(".py")
        && (path.split('/').any(|segment| segment == "tests")
            || name.starts_with("test_")
            || name.ends_with("_test.py"))
}

/// Match conventional test filenames even when a test exercises a CLI.
fn tests_named_for(paths: &BTreeSet<String>, module: &str) -> BTreeSet<String> {
    let name = module
        .rsplit('/')
        .next()
        .unwrap_or(module)
        .trim_end_matches(".py");
    let names = [format!("test_{name}.py"), format!("{name}_test.py")];
    paths
        .iter()
        .filter(|path| {
            names
                .iter()
                .any(|name| path.rsplit('/').next() == Some(name))
        })
        .cloned()
        .collect()
}

/// Read declaration values without interpreting their contents as Git pathspecs.
fn values<'a>(trailers: &'a str, key: &str) -> BTreeSet<&'a str> {
    trailers
        .lines()
        .filter_map(|line| line.split_once(':'))
        .filter(|(field, _)| field.eq_ignore_ascii_case(key))
        .map(|(_, value)| value.trim())
        .collect()
}

/// Recover retired paths from the patch when the language exception declares a port.
fn changed_python(commit: &str, parent: &str) -> Result<Vec<String>, String> {
    let changed = git(&[
        "diff",
        "--no-renames",
        "--diff-filter=D",
        "--name-only",
        "-z",
        parent,
        commit,
    ])?;
    Ok(changed
        .split_terminator('\0')
        .filter(|path| {
            matches!(
                blocked_language(path, parent),
                Some(BlockedLanguage::Python)
            )
        })
        .map(str::to_owned)
        .collect())
}

struct Batch<'a> {
    base: &'a str,
    head: &'a str,
    base_paths: BTreeSet<String>,
    head_paths: BTreeSet<String>,
    policy_at_base: bool,
}

/// Resolve a Python declaration against the parent or the tree before the batch.
fn original_tree<'a>(
    path: &str,
    parent: &'a str,
    prior: &BTreeSet<String>,
    batch: &'a Batch<'_>,
) -> Option<&'a str> {
    let tree = if prior.contains(path) {
        parent
    } else if batch.base_paths.contains(path) {
        batch.base
    } else {
        return None;
    };
    matches!(blocked_language(path, tree), Some(BlockedLanguage::Python)).then_some(tree)
}

/// Verify that the tip removed the source and tests or records the exact live production callers.
fn check_port(
    commit: &str,
    parent: &str,
    batch: &Batch<'_>,
    trailers: &str,
    diagnostics: &mut Vec<String>,
) -> Result<(), String> {
    let mut modules = values(trailers, "Ported-From");
    let mut declared_tests = values(trailers, "Ported-Test");
    let caller_exceptions = values(trailers, "Port-Caller");
    let inferred;
    if values(trailers, "Python-Edit")
        .iter()
        .any(|value| matches!(value.split_whitespace().next(), Some("port" | "D-7215")))
        && (batch.policy_at_base || active(parent)?)
    {
        inferred = changed_python(commit, parent)?;
        for path in &inferred {
            if test_file(path) {
                declared_tests.insert(path);
            } else {
                modules.insert(path);
            }
        }
    }
    if modules.is_empty() && declared_tests.is_empty() && caller_exceptions.is_empty() {
        return Ok(());
    }

    let prior = paths(parent)?;
    let mut tests = BTreeSet::new();
    for test in declared_tests {
        if original_tree(test, parent, &prior, batch).is_some() {
            tests.insert(test.to_owned());
        } else {
            diagnostics.push(format!("FAIL {commit}: invalid Ported-Test path {test:?}"));
        }
    }
    let mut used_exceptions = BTreeSet::new();
    for module in modules {
        let Some(origin) = original_tree(module, parent, &prior, batch) else {
            diagnostics.push(format!(
                "FAIL {commit}: invalid Ported-From path {module:?}"
            ));
            continue;
        };
        let mut old_refs = references(origin, module)?;
        if origin != batch.base && batch.base_paths.contains(module) {
            old_refs.extend(references(batch.base, module)?);
        }
        let refs = references(batch.head, module)?;
        tests.extend(tests_named_for(&prior, module));
        tests.extend(tests_named_for(&batch.base_paths, module));
        tests.extend(
            old_refs
                .union(&refs)
                .filter(|path| test_file(path))
                .cloned(),
        );
        let live: BTreeSet<&str> = refs
            .iter()
            .map(String::as_str)
            .filter(|path| !test_file(path))
            .collect();
        let persists = batch.head_paths.contains(module);
        if persists {
            used_exceptions.extend(
                caller_exceptions
                    .iter()
                    .copied()
                    .filter(|p| live.contains(p)),
            );
            if live.is_empty() || !live.is_subset(&caller_exceptions) {
                diagnostics.push(format!("FAIL {commit}: port leaves Python module {module}; delete it or name remaining callers with Port-Caller"));
            }
        }
        for caller in live {
            if !persists || !caller_exceptions.contains(caller) {
                diagnostics.push(format!(
                    "FAIL {commit}: {caller} still imports ported module {module}"
                ));
            }
        }
    }
    for caller in caller_exceptions.difference(&used_exceptions) {
        diagnostics.push(format!(
            "FAIL {commit}: Port-Caller {caller:?} is not a live caller of a retained module"
        ));
    }
    for test in tests {
        if batch.head_paths.contains(&test) {
            diagnostics.push(format!(
                "FAIL {commit}: port leaves Python test {test}; port its coverage and delete it"
            ));
        }
    }
    Ok(())
}

/// Check port trailers only on commits in this batch, resolving removals at its tip.
pub(super) fn check(base: &str, head: &str) -> Result<Vec<String>, String> {
    let range = format!("{base}..{head}");
    let log = git(&[
        "log",
        "--no-notes",
        "--format=%H %P",
        "--regexp-ignore-case",
        "--extended-regexp",
        "--grep=^(Ported-From|Ported-Test|Port-Caller):|^Python-Edit: (port|D-7215) ",
        &range,
        "--",
    ])?;
    let mut diagnostics = Vec::new();
    let baseline_active = active(base)?;
    if !log.is_empty() {
        let batch = Batch {
            base,
            head,
            base_paths: paths(base)?,
            head_paths: paths(head)?,
            policy_at_base: baseline_active,
        };
        for commit in log.lines() {
            let mut parts = commit.split_whitespace();
            let sha = parts.next().ok_or("missing port revision")?;
            let parent = parts.next().ok_or("port commit needs a parent")?;
            let trailers = git(&["show", "-s", "--no-notes", TRAILERS, sha])?;
            check_port(sha, parent, &batch, &trailers, &mut diagnostics)?;
        }
    }
    if baseline_active {
        let delta = git(&[
            "diff",
            "--no-renames",
            "--numstat",
            "-z",
            base,
            head,
            "--",
            "*.py",
        ])?;
        let mut net = 0_i64;
        for row in delta.split_terminator('\0') {
            let mut fields = row.splitn(3, '\t');
            let added = fields.next().ok_or("invalid Python line statistics")?;
            let removed = fields.next().ok_or("invalid Python line statistics")?;
            if (added, removed) != ("-", "-") {
                net += added.parse::<i64>().map_err(|err| err.to_string())?
                    - removed.parse::<i64>().map_err(|err| err.to_string())?;
            }
        }
        if net > 0 {
            diagnostics.push(format!(
                "FAIL {head}: committed Python line count grew by {net}"
            ));
        }
    }
    Ok(diagnostics)
}

/// Print the checked-in inventory at HEAD, including tracked callers that still use legacy code.
pub(super) fn report() -> Result<(), String> {
    enter_repository_root()?;
    let head = git(&["rev-parse", "--verify", "HEAD"])?;
    let head = head.trim();
    let inventory = blob(head, INVENTORY)?;
    let tracked = paths(head)?;
    for (index, row) in inventory.lines().enumerate() {
        if row.trim().is_empty() || row.starts_with('#') {
            continue;
        }
        let fields: Vec<_> = row.split('\t').collect();
        let [module, rust, test, rust_test] = fields.as_slice() else {
            return Err(format!("{INVENTORY}:{}: expected four fields", index + 1));
        };
        if !tracked.contains(*rust) || !tracked.contains(*rust_test) {
            return Err(format!(
                "{INVENTORY}:{}: untracked Rust counterpart",
                index + 1
            ));
        }
        if tracked.contains(*module) {
            let callers = references(head, module)?
                .into_iter()
                .filter(|path| !test_file(path))
                .collect::<Vec<_>>();
            let callers = if callers.is_empty() {
                "none".into()
            } else {
                callers.join(",")
            };
            println!("PYTHON MODULE {module} rust={rust} callers={callers}");
        }
        if tracked.contains(*test) {
            println!("PYTHON TEST {test} rust={rust_test}");
        }
    }
    Ok(())
}
