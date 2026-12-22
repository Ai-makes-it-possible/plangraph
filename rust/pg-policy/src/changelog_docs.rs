//! Arguments and display for the D-653 range gate and the capability registry of its head.
use pg_policy::capability_registry;
use pg_worker_core::{changelog_docs, writer_docs_map};
use std::{env, path::PathBuf};

/// Evaluate the requested range and return the compatibility command's exit code.
pub(super) fn run(args: &[String]) -> i32 {
    match run_inner(args) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("check-changelog-docs: {error}");
            2
        }
    }
}

/// Accept the legacy flags, environment fallback, and warn-only exit behavior.
fn run_inner(args: &[String]) -> Result<i32, String> {
    let mut base = None;
    let mut head = None;
    let mut today = None;
    let mut cwd = None;
    let mut warn = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let (flag, inline) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(flag, value)| (flag, Some(value)));
        let mut value = || {
            inline
                .map(str::to_owned)
                .or_else(|| args.next().cloned())
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag {
            "--base" => base = Some(value()?),
            "--head" => head = Some(value()?),
            "--today" => today = Some(value()?),
            "--cwd" => cwd = Some(PathBuf::from(value()?)),
            "--warn-only" if inline.is_none() => warn = true,
            "-h" | "--help" if inline.is_none() => {
                println!("check-changelog-docs [--base REV] [--head REV] [--today YYYY-MM-DD] [--cwd DIR] [--warn-only]");
                return Ok(0);
            }
            _ => return Err(format!("unknown argument {arg}")),
        }
    }
    let base = base
        .filter(|value| !value.is_empty())
        .or_else(|| {
            env::var("CHANGELOG_BASE")
                .ok()
                .filter(|value| !value.is_empty())
        })
        .unwrap_or_else(|| "origin/main".into());
    let head = head
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "HEAD".into());
    let today = today.filter(|value| !value.is_empty()).or_else(|| {
        env::var("CHANGELOG_DOCS_TODAY")
            .ok()
            .filter(|value| !value.is_empty())
    });
    let root = cwd.unwrap_or_else(|| PathBuf::from("."));
    let checked = changelog_docs::check(&root, &base, &head, today.as_deref())
        .and_then(|report| Ok((report, capability_registry::check(&root, &head)?)));
    let (report, registry) = match checked {
        Ok(checked) => checked,
        Err(error) if error.starts_with("the cwd is not in a git checkout") => {
            eprintln!("check-changelog-docs: {error}");
            return Ok(1);
        }
        Err(error) => {
            let prefix = if warn { "warning: " } else { "" };
            println!("{prefix}check-changelog-docs: {error}");
            return Ok(i32::from(!warn));
        }
    };
    for note in &registry.notes {
        println!("note: {note}");
    }
    for note in &report.notes {
        println!("{note}");
    }
    let problems = report
        .problems
        .iter()
        .chain(&report.docs_errors)
        .chain(&registry.refusals);
    let (prefix, warnings, errors) = if warn {
        (
            "warning",
            report.docs_warnings.len() + report.docs_errors.len(),
            0,
        )
    } else {
        ("FAIL", report.docs_warnings.len(), report.docs_errors.len())
    };
    for problem in problems {
        println!("{prefix}: {problem}");
    }
    for warning in &report.docs_warnings {
        println!("warning: {warning}");
    }
    if let Some(count) = report.unmapped_sources {
        println!("docs-map coverage: {count} existing unmapped source path(s)");
    }
    let blocked = !report.problems.is_empty() || !registry.refusals.is_empty();
    let fail = !warn && (blocked || errors > 0);
    let verdict = if fail { "FAIL" } else { "ok" };
    println!(
        "check-changelog-docs: {verdict} - {} path(s), changelog {}, docs-map {warnings} warning(s)/{errors} error(s)",
        report.paths, report.changelog,
    );
    Ok(i32::from(fail))
}

/// Print a sorted map from a committed revision in the current checkout.
pub(super) fn render(args: &[String], unmapped: bool) -> i32 {
    let render = if unmapped {
        writer_docs_map::render_unmapped
    } else {
        writer_docs_map::render
    };
    let result = match args {
        [] => render(std::path::Path::new("."), "HEAD"),
        [revision] => render(std::path::Path::new("."), revision),
        _ => Err(
            "usage: pg-policy --render-docs-map [REV] or --render-docs-map-unmapped [REV]".into(),
        ),
    };
    match result {
        Ok(map) => {
            print!("{map}");
            0
        }
        Err(error) => {
            eprintln!("render-docs-map: {error}");
            1
        }
    }
}
