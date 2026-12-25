//! New-code language policy. All authority is read from committed revisions.
mod changelog_docs;
mod ci_docs_only;
mod keeper_collection;
mod known_plan_item_keys;
mod part_entry;
mod plan_items;
mod test_sources;

use pg_policy::git;
use regex::Regex;
use std::{env, path::Path};

/// Check language policy over the caller's range using the base's operator index.
fn run(args: &[String]) -> Result<Vec<String>, String> {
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
    pg_policy::enter_repository_root()?;
    let base = git(&["rev-parse", "--verify", &format!("{base}^{{commit}}")])?;
    let head = git(&["rev-parse", "--verify", &format!("{head}^{{commit}}")])?;
    let (base, head) = (base.trim(), head.trim());
    if base == head {
        return Err("base is HEAD itself".into());
    }
    let old = git(&["merge-base", base, head])?;
    let old = old.trim();
    let mut errors = pg_policy::check(old, head)?;
    errors.extend(pg_worker_core::retired::regressions(
        Path::new("."),
        old,
        head,
    )?);
    errors.extend(keeper_collection::regressions(Path::new("."), old, head)?);
    errors.extend(known_plan_item_keys::check_configured(base, head)?);
    Ok(errors)
}

fn class_search(args: &[String]) -> Result<Vec<String>, String> {
    let train_delta = args.first().is_some_and(|arg| arg == "--train-delta");
    let validate_range = args.first().is_some_and(|arg| arg == "--range");
    let range_commits;
    let revisions = if validate_range {
        let [_, base] = args else {
            return Err("--class-search --range needs a base revision".into());
        };
        range_commits = git(&[
            "log",
            "--no-notes",
            "--format=%H",
            "--grep=^Class-Search:",
            "--end-of-options",
            &format!("{base}..HEAD"),
            "--",
        ])?;
        range_commits.lines().collect::<Vec<_>>()
    } else {
        let revisions = if train_delta { &args[1..] } else { args };
        if revisions.is_empty() {
            return Err("--class-search needs at least one fix revision".into());
        }
        revisions.iter().map(String::as_str).collect()
    };
    let format = Regex::new(
        r"^Class-Search: (?:([0-9a-f]{8}) )?(\S.*) -> ([0-9]+) hits?, ([0-9]+) changed$",
    )
    .unwrap();
    let resolution = Regex::new(r"^Train [0-9]+: resolve(?:\s|$)").unwrap();
    let valid_counts = |fields: &regex::Captures<'_>| {
        let hits = fields[3].parse::<usize>();
        let changed = fields[4].parse::<usize>();
        matches!((hits, changed), (Ok(hits), Ok(changed)) if changed <= hits)
    };

    let mut findings = Vec::new();
    for revision in revisions {
        let message = git(&[
            "show",
            "--no-patch",
            "--no-notes",
            "--format=%H%x00%P%x00%s%x00%b",
            "--end-of-options",
            &format!("{revision}^{{commit}}"),
            "--",
        ])?;
        let mut fields = message.splitn(4, '\0');
        let [Some(sha), Some(parents), Some(subject), Some(body)] =
            std::array::from_fn(|_| fields.next())
        else {
            return Err("malformed commit message".into());
        };
        if train_delta && parents.split_whitespace().count() == 1 && resolution.is_match(subject) {
            continue;
        }
        let mut inline = false;
        let mut malformed = Vec::new();
        for line in body
            .lines()
            .filter(|line| line.starts_with("Class-Search:"))
        {
            match format.captures(line) {
                Some(record) if valid_counts(&record) => inline |= record.get(1).is_none(),
                _ => malformed.push(line),
            }
        }
        if (malformed.is_empty() && (inline || validate_range))
            || later_class_search(&format, sha, valid_counts)?
        {
            continue;
        }
        let detail = if malformed.is_empty() {
            String::new()
        } else {
            format!(
                ": {}; expected `Class-Search: <pattern> -> <n> hits, <m> changed` (`hit` for 1, nothing after `changed`, m <= n)",
                malformed.join("; ")
            )
        };
        findings.push(format!(
            "{sha}: missing or invalid Class-Search in fix commit body or a later commit on HEAD{detail}"
        ));
    }
    Ok(findings)
}

fn later_class_search(
    format: &Regex,
    sha: &str,
    valid_counts: impl Fn(&regex::Captures<'_>) -> bool,
) -> Result<bool, String> {
    let prefix = &sha[..8];
    let later = git(&[
        "log",
        "--no-notes",
        "--ancestry-path",
        "--format=%b",
        "--fixed-strings",
        &format!("--grep=Class-Search: {prefix} "),
        &format!("{sha}..HEAD"),
        "--",
    ])?;
    if !later.lines().any(|line| {
        format.captures(line).is_some_and(|record| {
            record.get(1).is_some_and(|short| short.as_str() == prefix) && valid_counts(&record)
        })
    }) {
        return Ok(false);
    }
    let matches = git(&["rev-parse", &format!("--disambiguate={prefix}")])?;
    Ok(matches.trim() == sha)
}

/// Judge the committed files of a data repository against its line cap.
fn data_file_size(args: &[String]) -> Result<Vec<String>, String> {
    let [repo_flag, repo, base_flag, base, head_flag, head] = args else {
        return Err("--check-data-file-size needs --repo DIR --base REV --head REV".into());
    };
    if [repo_flag, base_flag, head_flag] != ["--repo", "--base", "--head"] {
        return Err("--check-data-file-size needs --repo DIR --base REV --head REV".into());
    }
    pg_worker_core::writer_result::check_data_file_size(Path::new(repo), base, head)
}

/// Run the native fast-check policy sequence using one Cargo-built executable.
fn fast_check(args: &[String]) -> Result<Vec<String>, String> {
    let [flag, base] = args else {
        return Err("--fast-check needs --base REV".into());
    };
    if flag != "--base" {
        return Err("--fast-check needs --base REV".into());
    }
    let diagnostics = test_sources::check(Path::new("."))?;
    if !diagnostics.is_empty() {
        return Ok(diagnostics);
    }
    let diagnostics = run(args)?;
    if !diagnostics.is_empty() {
        return Ok(diagnostics);
    }
    class_search(&["--range".into(), base.clone()])
}

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--check-changelog-docs") => std::process::exit(changelog_docs::run(&args[1..])),
        Some("--docs-only-gate") => std::process::exit(ci_docs_only::run(&args[1..])),
        Some("--skill-links-can-break") => {
            std::process::exit(ci_docs_only::skill_links(&args[1..]))
        }
        Some("--render-docs-map") => std::process::exit(changelog_docs::render(&args[1..], false)),
        Some("--render-docs-map-unmapped") => {
            std::process::exit(changelog_docs::render(&args[1..], true))
        }
        _ => {}
    }
    if args.as_slice() == ["--python-ports"] {
        if let Err(error) = pg_policy::report_python_ports() {
            eprintln!("python-ports: {error}");
            std::process::exit(1);
        }
        return;
    }
    let result = if args
        .first()
        .is_some_and(|arg| arg == "--plan-item-trailers")
    {
        plan_items::run(&args[1..])
    } else if args
        .first()
        .is_some_and(|arg| arg == "--known-plan-item-keys")
    {
        known_plan_item_keys::run(&args[1..])
    } else if args.first().is_some_and(|arg| arg == "--part-entry") {
        part_entry::run(&args[1..]).map_err(|e| format!("part-entry: {e}"))
    } else if args.first().is_some_and(|arg| arg == "--class-search") {
        class_search(&args[1..])
    } else if args
        .first()
        .is_some_and(|arg| arg == "--check-data-file-size")
    {
        data_file_size(&args[1..])
    } else if args.first().is_some_and(|arg| arg == "--fast-check") {
        fast_check(&args[1..])
    } else {
        run(&args)
    };
    let advisory = args
        .first()
        .is_some_and(|arg| arg == "--plan-item-trailers");
    match result {
        Ok(errors) => {
            for error in &errors {
                println!("{error}");
            }
            std::process::exit(i32::from(!advisory && !errors.is_empty()));
        }
        Err(error) => {
            println!("check-new-code-lang: {error}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use pg_policy::matches;
    #[test]
    fn glob_segments_and_recursive_patterns() {
        assert!(matches("tests/a/test_x.py", "tests/**/test_*.py"));
        assert!(matches("tests/test_x.py", "tests/**/test_*.py"));
        assert!(!matches("tests/a/test_x.py", "tests/test_*.py"));
        assert!(matches("a1.py", "a[0-9].py"));
    }
}
