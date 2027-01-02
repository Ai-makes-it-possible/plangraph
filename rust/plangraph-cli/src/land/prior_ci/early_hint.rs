//! Bind a Cargo rerun hint that precedes its failed libtest group to that group.
//!
//! The general reader pairs a hint only with a group that already ended. It is asked first and
//! its answer stands. This reader is asked only when the general one named nothing, and it
//! accepts exactly one shape: one program with its `Running` line, one hint, its own failed
//! cases and its one result line after the last case. Anything else names nothing.

use super::{normalized, Check};
use crate::ci_watch::train_reds;
use std::collections::BTreeSet;

const HINT: &str = "error: test failed, to rerun pass ";

/// The target a hint names, as its own words say it.
struct Hint {
    package: String,
    kind: &'static str,
    name: Option<String>,
}

/// Exactly one package and one target choice, each with its value and nothing else.
fn parse_hint(line: &str) -> Option<Hint> {
    let words = line
        .strip_prefix(HINT)?
        .strip_prefix('`')?
        .strip_suffix('`')?
        .split(' ')
        .collect::<Vec<_>>();
    let (mut package, mut kind, mut name) = (None, None, None);
    let mut words = words.into_iter();
    while let Some(word) = words.next() {
        match word {
            "-p" if package.is_none() => package = Some(words.next()?.to_owned()),
            "--lib" if kind.is_none() => kind = Some("lib"),
            "--test" if kind.is_none() => {
                (kind, name) = (Some("test"), Some(words.next()?.to_owned()))
            }
            "--bin" if kind.is_none() => {
                (kind, name) = (Some("bin"), Some(words.next()?.to_owned()))
            }
            _ => return None,
        }
    }
    Some(Hint {
        package: package.filter(|package| !package.is_empty())?,
        kind: kind?,
        name: name.filter(|name| !name.is_empty()),
    })
}

/// The executable's own name: its file name without the build hash and `.exe`.
fn executable_name(path: &str) -> Option<String> {
    let file = path.rsplit(['/', '\\']).next()?;
    let file = file.strip_suffix(".exe").unwrap_or(file);
    let (stem, hash) = file.rsplit_once('-')?;
    (!stem.is_empty() && !hash.is_empty() && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| stem.to_owned())
}

/// Whether the program of a `Running` line is the target of the hint. A `--bin` is compared with
/// the executable's name, a test with its source file and its executable.
fn runs_target(line: &str, hint: &Hint) -> bool {
    let Some(rest) = line.strip_prefix("     Running ") else {
        return false;
    };
    let Some((source, executable)) = rest
        .strip_suffix(')')
        .and_then(|rest| rest.rsplit_once(" ("))
    else {
        return false;
    };
    let source = source.replace('\\', "/");
    let executable = executable_name(executable);
    let same = |name: &str| executable.as_deref() == Some(&name.replace('-', "_"));
    match (hint.kind, hint.name.as_deref()) {
        ("lib", _) => source == "unittests src/lib.rs" && same(&hint.package),
        ("test", Some(name)) => {
            [format!("tests/{name}.rs"), format!("tests/{name}/main.rs")].contains(&source)
                && same(name)
        }
        ("bin", Some(name)) => {
            [
                format!("unittests src/bin/{name}.rs"),
                format!("unittests src/bin/{name}/main.rs"),
                "unittests src/main.rs".to_owned(),
            ]
            .contains(&source)
                && same(name)
        }
        _ => false,
    }
}

/// The count of a libtest result line that reports a failure.
fn failed_count(line: &str) -> Option<usize> {
    let rest = line.strip_prefix("test result: FAILED. ")?;
    let (_, failed) = rest.split_once("; ")?;
    failed.split_once(" failed")?.0.parse().ok()
}

/// The hints of Cargo's final list of failed targets, and whether the list is there.
fn failed_list(lines: &[&str]) -> Option<Option<Vec<String>>> {
    let heads = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| {
            line.starts_with("error: ")
                && (line.ends_with(" target failed:") || line.ends_with(" targets failed:"))
        })
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    let [head] = heads[..] else {
        return if heads.is_empty() { Some(None) } else { None };
    };
    let count = lines[head]["error: ".len()..]
        .split(' ')
        .next()?
        .parse::<usize>()
        .ok()?;
    let entries = lines[head + 1..]
        .iter()
        .take_while(|line| line.starts_with("    `"))
        .map(|line| line.trim().to_owned())
        .collect::<Vec<_>>();
    (entries.len() == count).then_some(Some(entries))
}

/// The lines the forge attributes to the failed step, each stripped of its job and step prefix.
fn step_lines(log: &str, step: &str) -> String {
    if step.is_empty() {
        return String::new();
    }
    log.lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let (_job, name, text) = (fields.next()?, fields.next()?, fields.next()?);
            (name == step).then_some(text)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The selectors of one early-hinted libtest group in the output of the sole failed step, or
/// nothing when that output is anything else.
pub(super) fn bind(log: &str, step: &str) -> BTreeSet<Check> {
    bind_group(&normalized(&step_lines(log, step))).unwrap_or_default()
}

#[derive(Default)]
struct Program {
    running: usize,
    hints: Vec<usize>,
    results: Vec<usize>,
    cases: Vec<(usize, String)>,
    failed_result: bool,
}

fn bind_group(log: &str) -> Option<BTreeSet<Check>> {
    let lines = log.lines().collect::<Vec<_>>();
    let mut programs: Vec<Program> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let text = line.trim_start();
        if line.contains("error: could not compile")
            || line.contains("process didn't exit successfully")
            || text.starts_with("error[E")
        {
            return None;
        }
        if text.starts_with("Nextest run ID")
            || text.starts_with("Summary [")
            || (text.starts_with("Starting ") && text.contains(" tests across "))
        {
            return None;
        }
        // another command or guard in the step could account for its failure
        if text.starts_with("Running `") || text.starts_with("repository guard") {
            return None;
        }
        if text.starts_with("Running ") || text.starts_with("Doc-tests ") {
            programs.push(Program {
                running: index,
                ..Program::default()
            });
            continue;
        }
        let case = line
            .strip_prefix("test ")
            .and_then(|rest| rest.strip_suffix(" ... FAILED"));
        let evidence = text.starts_with(HINT) || text.starts_with("test result:") || case.is_some();
        let Some(program) = programs.last_mut() else {
            if evidence {
                return None;
            }
            continue;
        };
        if text.starts_with(HINT) {
            program.hints.push(index);
        } else if text.starts_with("test result:") {
            program.results.push(index);
            program.failed_result |= text.starts_with("test result: FAILED");
        } else if let Some(name) = case {
            program.cases.push((index, name.to_owned()));
        }
    }
    // a program that ends without a result line died or is cut off
    if programs.iter().any(|program| program.results.is_empty()) {
        return None;
    }
    let mut failed = programs.iter().filter(|program| {
        !program.hints.is_empty() || !program.cases.is_empty() || program.failed_result
    });
    let program = failed.next().filter(|_| failed.next().is_none())?;
    let ([hint_at], [result]) = (&program.hints[..], &program.results[..]) else {
        return None;
    };
    let hint = parse_hint(lines[*hint_at])?;
    let names = program
        .cases
        .iter()
        .map(|(_, name)| name.as_str())
        .collect::<BTreeSet<_>>();
    let (first, last) = (program.cases.first()?.0, program.cases.last()?.0);
    if !(program.running < *hint_at
        && *hint_at < *result
        && program.running < first
        && last < *result)
        || names.len() != program.cases.len()
        || failed_count(lines[*result]) != Some(names.len())
        || !runs_target(lines[program.running], &hint)
    {
        return None;
    }
    if let Some(entries) = failed_list(&lines)? {
        if entries != [lines[*hint_at].strip_prefix(HINT)?] {
            return None;
        }
    }
    let binary = match (hint.kind, hint.name.as_deref()) {
        ("lib", _) => hint.package.clone(),
        ("test", Some(name)) => format!("{}::{name}", hint.package),
        ("bin", Some(name)) => format!("{}::bin/{name}", hint.package),
        _ => return None,
    };
    let mut selected = BTreeSet::new();
    for name in names {
        let selector = format!("{binary} {name}");
        train_reds::rust_case(&selector)?;
        selected.insert(Check::Rust(selector));
    }
    Some(selected)
}
