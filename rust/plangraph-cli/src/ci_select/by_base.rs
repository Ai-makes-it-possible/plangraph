//! Suite selection by the base program; the pull request's program joins only when the selector differs.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;
use std::{env, fs, io};

use pg_worker_core::{ci_docs_only::KEYS, git::git_bytes};

use super::{command, dispatch, merge_only, selection};

/// Path prefixes of what the selector is built from. Cargo.lock and the toolchain pin are matched
/// by name and never read, so they are not on it.
const SOURCES: [&str; 13] = [
    "rust/plangraph-cli/Cargo.toml",
    "rust/plangraph-cli/src/ci_select/",
    "rust/plangraph-cli/src/deploy_manifest/scan.rs",
    "rust/plangraph-cli/src/fast_check_packages.rs",
    "rust/plangraph-cli/src/land/main_gh.rs",
    "rust/plangraph-cli/src/lib.rs",
    "rust/plangraph-cli/src/live_page.rs",
    "rust/plangraph-cli/src/main.rs",
    "rust/plangraph-cli/src/writer_gates.rs",
    "rust/worker-core/src/ci_docs_only.rs",
    "rust/worker-core/src/git",
    "rust/worker-core/src/host_command",
    "rust/worker-core/src/writer_docs_map",
];

/// The changed selector sources; an error means the change cannot be read.
fn changed_sources(root: &Path, selector: &[String]) -> Result<Vec<String>, String> {
    let args = command::select_args(selector)?;
    let base = dispatch::comparison_base(root, &args)?;
    let head = args.get("head");
    if base.is_empty() || head.is_empty() {
        return Err("no base or no head".into());
    }
    let range = format!("{base}...{head}");
    let diff = git_bytes(root, &["diff", "--no-renames", "--name-only", "-z", &range])
        .map_err(|error| error.to_string())?;
    Ok(selection::paths(&diff)
        .into_iter()
        .filter(|path| SOURCES.iter().any(|prefix| path.starts_with(prefix)))
        .collect())
}

fn fields(report: &str) -> BTreeMap<&str, String> {
    report
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key, value.to_owned()))
        .collect()
}

/// Keep every suite either report names; whatever narrows a run needs both. The tree guard mode is the
/// base's: its ci-gate computes the mode itself and takes no other.
fn union(base: &str, candidate: &str) -> String {
    let (base, candidate) = (fields(base), fields(candidate));
    let either = [&base, &candidate];
    let mut both = candidate.clone();
    both.extend(base.clone());
    for (key, value) in &mut both {
        if either
            .iter()
            .any(|report| report.get(key).is_some_and(|v| v == "true"))
        {
            *value = "true".into();
        }
    }
    if !either.iter().all(|report| report.contains_key("affected")) {
        both.remove("affected");
    }
    // A reason to skip every suite holds only when both programs have one; then the base's stands,
    // unless one of them read the earlier run as failed: no suite is selected, so ci-gate has to see that.
    let reasons = ["tested", "evidence", "duplicate"];
    let skips = |report: &BTreeMap<&str, String>| {
        report.contains_key("tested") || report.contains_key("duplicate")
    };
    let agreed = skips(&base) && skips(&candidate);
    for key in reasons {
        both.remove(key);
        if let Some(value) = base.get(key).filter(|_| agreed) {
            both.insert(key, value.clone());
        }
    }
    let failed =
        |report: &&BTreeMap<&str, String>| report.get("duplicate").is_some_and(|v| v == "failure");
    if agreed && either.into_iter().any(|report| failed(&report)) {
        both.retain(|key, _| !reasons.contains(key));
        both.insert("duplicate", "failure".into());
    }
    // No package list, or a blank one, means the whole workspace.
    let rust: Vec<_> = either
        .iter()
        .filter(|report| report.get("rust").is_some_and(|v| v == "true"))
        .map(|report| {
            report
                .get("rust-packages")
                .filter(|names| !names.trim().is_empty())
        })
        .collect();
    if rust.len() == 2 {
        match (rust[0], rust[1]) {
            (Some(one), Some(other)) => {
                let names: BTreeSet<_> = one
                    .split_whitespace()
                    .chain(other.split_whitespace())
                    .collect();
                let names = names.into_iter().collect::<Vec<_>>().join(" ");
                both.insert("rust-packages", names);
            }
            _ => drop(both.remove("rust-packages")),
        }
    } else if let [only] = rust[..] {
        match only {
            Some(names) => drop(both.insert("rust-packages", names.clone())),
            None => drop(both.remove("rust-packages")),
        }
    }
    both.iter()
        .map(|(key, value)| format!("{key}={value}\n"))
        .collect()
}

/// Run a selection with its outputs in `output` and its printing on the log.
fn report(mut program: Command, output: &Path) -> Result<String, String> {
    let status = program
        .env("GITHUB_OUTPUT", output)
        .env_remove("GITHUB_STEP_SUMMARY")
        .stdout(io::stderr())
        .status()
        .map_err(|error| error.to_string())?;
    if !status.success() {
        return Err(status.to_string());
    }
    fs::read_to_string(output).map_err(|error| format!("{}: {error}", output.display()))
}

/// `argv` is the pull request's selection command, ending in `-- ci select <options>`.
pub(super) fn run(root: &Path, argv: &[String]) -> Result<(), String> {
    let at = argv
        .windows(3)
        .position(|words| words == ["--", "ci", "select"])
        .ok_or("expected the candidate's command ending in -- ci select")?;
    let selector = &argv[at + 3..];
    if selector.iter().any(|word| word == "--json") {
        return Err("--json prints one program's record; run ci select for it".into());
    }
    eprintln!("selector sources: {}", SOURCES.join(" "));
    match changed_sources(root, selector) {
        Ok(changed) if changed.is_empty() => {
            eprintln!("suite selection: the base program alone; no selector source changed");
            return command::select(root, selector);
        }
        Ok(changed) => eprintln!(
            "suite selection: base and pull request programs; changed: {}",
            changed.join(" ")
        ),
        Err(error) => eprintln!(
            "suite selection: base and pull request programs; the change cannot be read: {error}"
        ),
    }
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut base = Command::new(env::current_exe().map_err(|error| error.to_string())?);
    base.args(["ci", "select"]).args(selector);
    let base = report(base, &dir.path().join("base")).unwrap_or_else(|error| {
        eprintln!("::warning::The base program could not select, so every suite runs: {error}");
        KEYS.iter().map(|key| format!("{key}=true\n")).collect()
    });
    let mut candidate = Command::new(&argv[0]);
    candidate.args(&argv[1..]);
    let candidate = report(candidate, &dir.path().join("candidate"))
        .map_err(|error| format!("the pull request's program failed: {error}"))?;
    let union = union(&base, &candidate);
    if selector
        .windows(2)
        .any(|words| words == ["--event", "pull_request"])
    {
        merge_only::summarize(&union)?;
    }
    if env::var_os("GITHUB_OUTPUT").is_some_and(|path| !path.is_empty()) {
        command::append("GITHUB_OUTPUT", &union)?;
    }
    print!("{union}");
    Ok(())
}

#[cfg(test)]
#[path = "by_base_tests.rs"]
mod tests;
