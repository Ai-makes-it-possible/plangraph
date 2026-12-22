//! Interpret Cargo and libtest output for pinned baseline comparisons.
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Component, Path},
    process::Output,
};

/// Read an option in its separate or equals form, before the libtest arguments.
pub(super) fn values<'a>(args: &'a [String], name: &'a str) -> impl Iterator<Item = &'a str> {
    args.iter()
        .take_while(|arg| *arg != "--")
        .enumerate()
        .filter_map(move |(i, arg)| {
            if arg == name {
                return args.get(i + 1).map(String::as_str);
            }
            arg.strip_prefix(name)?.strip_prefix('=')
        })
}

/// The replay resolves recorded paths relative to each detached revision.
pub(super) fn local_path(path: &Path) -> bool {
    path.components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
}

/// Refuse checkout paths that resolve through a symlink outside the pinned checkout.
pub(super) fn inside_checkout(root: &Path, cwd: &Path, argv: &[String]) -> bool {
    let Ok(root) = root.canonicalize() else {
        return false;
    };
    let Ok(cwd) = root.join(cwd).canonicalize() else {
        return false;
    };
    cwd.starts_with(&root)
        && values(argv, "--manifest-path").all(|path| match cwd.join(path).canonicalize() {
            Ok(manifest) => manifest.starts_with(&root),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        })
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct FailedTest {
    package: String,
    binary: String,
    test: String,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Observation {
    pub(super) head_sha: String,
    pub(super) outcome: String,
    pub(super) exit_code: Option<i32>,
    pub(super) test_count: Option<u64>,
    pub(super) failed_test: Option<FailedTest>,
    #[serde(default)]
    pub(super) passed_original: bool,
}

impl Observation {
    /// Initialize an observation that grants no classification until a suite result is parsed.
    pub(super) fn new(sha: &str, outcome: &str) -> Self {
        Self {
            head_sha: sha.into(),
            outcome: outcome.into(),
            exit_code: None,
            test_count: None,
            failed_test: None,
            passed_original: false,
        }
    }

    /// Retain a failing command's status and refuse a zero exit without evidence.
    pub(super) fn capture_status(&self, argv: &[String]) -> Result<i32, String> {
        let status = self.exit_code.unwrap_or(1);
        if status == 0 && self.outcome != "passed" {
            return Err(format!(
                "{}: no completed passing tests for {argv:?}",
                self.outcome
            ));
        }
        Ok(status)
    }
}

/// Refuse definitive attribution until the original failing test repeats on the candidate.
pub(super) fn classify<'a>(
    original: &Observation,
    candidate: &'a Observation,
    base: &'a Observation,
) -> (&'static str, Option<&'a str>) {
    let reason = match candidate.outcome.as_str() {
        "failed" if candidate.failed_test == original.failed_test => match base.outcome.as_str() {
            "passed" if base.passed_original => return ("candidate_only", None),
            "passed" => "base_test_not_observed",
            "failed" if base.failed_test == original.failed_test => return ("inherited", None),
            "failed" => "base_failed_differently",
            other => other,
        },
        "passed" | "failed" => "candidate_did_not_repeat",
        other => other,
    };
    ("inconclusive", Some(reason))
}

/// Parse completed libtest summaries and bind the original test's result to its target.
pub(super) fn parse(
    sha: &str,
    root: &Path,
    cwd: &Path,
    argv: &[String],
    output: &Output,
    original: Option<&FailedTest>,
) -> Observation {
    let mut result = Observation::new(sha, "infrastructure_failed");
    result.exit_code = output.status.code();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if stderr.contains("no test target named")
        || stderr.contains("did not match any packages")
        || stderr.contains("no library targets found")
        || stderr.contains("no bin target named")
    {
        result.outcome = "missing_target".into();
        return result;
    }
    if stderr.contains("error: could not compile") || stderr.contains("error[E") {
        result.outcome = "compile_failed".into();
        return result;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !output.status.success()
        && stdout.lines().chain(stderr.lines()).any(|line| {
            matches!(
                line.trim(),
                "PG_URL required" | "Error: \"PG_URL required\""
            )
        })
    {
        return result;
    }
    let mut suites = Vec::new();
    let mut failed_name = None;
    let mut passed_original = false;
    for line in stdout.lines() {
        if let Some(test) = line
            .strip_prefix("test ")
            .and_then(|line| line.strip_suffix(" ... FAILED"))
        {
            failed_name = Some(test);
        }
        if let Some(test) = line
            .strip_prefix("test ")
            .and_then(|line| line.strip_suffix(" ... ok"))
        {
            passed_original |= original.is_some_and(|expected| expected.test == test);
        }
        if let Some(summary) = line.strip_prefix("test result: ") {
            let Some((verdict, numbers)) = summary.split_once(". ") else {
                return result;
            };
            let counts: Vec<u64> = numbers
                .split(';')
                .take(4)
                .filter_map(|field| field.split_whitespace().next()?.parse().ok())
                .collect();
            if counts.len() != 4 || verdict != if counts[1] == 0 { "ok" } else { "FAILED" } {
                return result;
            }
            let Some(executed) = counts[0]
                .checked_add(counts[1])
                .and_then(|n| n.checked_add(counts[3]))
            else {
                return result;
            };
            suites.push((
                executed,
                counts[1],
                failed_name.take(),
                std::mem::take(&mut passed_original),
            ));
        }
    }
    let total = suites.iter().map(|suite| suite.0).sum();
    if suites.is_empty() {
        return result;
    }
    result.test_count = Some(total);
    let failures: u64 = suites.iter().map(|suite| suite.1).sum();
    let targets: Vec<_> = stderr
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            line.strip_prefix("Running ")
                .filter(|target| !target.starts_with('`'))
                .map(Some)
                .or_else(|| line.starts_with("Doc-tests ").then_some(None))
        })
        .collect();
    if output.status.success() && failures == 0 {
        result.outcome = if total == 0 { "zero_tests" } else { "passed" }.into();
        result.passed_original = targets.len() == suites.len()
            && original.is_some_and(|expected| {
                targets
                    .iter()
                    .zip(&suites)
                    .any(|(target, (count, _, _, matched))| {
                        *count > 0
                            && *matched
                            && target
                                .and_then(|target| {
                                    test_identity(root, cwd, argv, target, &expected.test)
                                })
                                .as_ref()
                                == Some(expected)
                    })
            });
    } else if output.status.code() == Some(101) && failures == 1 {
        if targets.len() == suites.len() {
            for (target, (_, failed, name, _)) in targets.into_iter().zip(&suites) {
                if let (Some(target), 1, Some(name)) = (target, failed, name) {
                    result.failed_test = test_identity(root, cwd, argv, target, name);
                }
            }
        }
        if result.failed_test.is_some() {
            result.outcome = "failed".into();
        }
    }
    result
}

/// Identify the package from a unique selector or the source's owning Cargo manifest.
fn test_identity(
    root: &Path,
    cwd: &Path,
    argv: &[String],
    target: &str,
    name: &str,
) -> Option<FailedTest> {
    let (source, binary) = target.trim_end_matches(')').rsplit_once(" (")?;
    let binary = Path::new(binary).file_stem()?.to_str()?;
    let binary = binary
        .rsplit_once('-')
        .filter(|(_, hash)| hash.bytes().all(|c| c.is_ascii_hexdigit()))
        .map_or(binary, |(name, _)| name);
    let selected: Vec<_> = values(argv, "-p")
        .chain(values(argv, "--package"))
        .collect();
    let package = if let [package] = selected.as_slice() {
        package.split('@').next()?.to_owned()
    } else {
        let cwd = root.join(cwd);
        let anchor = values(argv, "--manifest-path")
            .last()
            .and_then(|manifest| cwd.join(manifest).parent().map(Path::to_owned))
            .unwrap_or(cwd);
        let source = anchor.join(source.strip_prefix("unittests ").unwrap_or(source));
        source
            .parent()?
            .ancestors()
            .take_while(|dir| dir.starts_with(root))
            .find_map(|dir| {
                let manifest = fs::read_to_string(dir.join("Cargo.toml"))
                    .ok()?
                    .parse::<toml::Value>()
                    .ok()?;
                Some(manifest.get("package")?.get("name")?.as_str()?.to_owned())
            })?
    };
    Some(FailedTest {
        package,
        binary: binary.to_owned(),
        test: name.to_owned(),
    })
}

#[cfg(all(test, unix))]
#[test]
fn round_two_doctests_preserve_other_suite_identities() {
    use std::os::unix::process::ExitStatusExt;
    let argv = ["cargo", "test", "-p", "fixture"].map(String::from);
    let target = Path::new(".");
    let expected = FailedTest {
        package: "fixture".into(),
        binary: "fixture".into(),
        test: "checks::answer".into(),
    };
    let output = Output {
        status: std::process::ExitStatus::from_raw(0),
        stderr:
            b"Running unittests src/lib.rs (target/debug/deps/fixture-aa)\n   Doc-tests fixture\n"
                .to_vec(),
        stdout: concat!(
            "test checks::answer ... ok\n",
            "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured;\n",
            "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured;\n",
        )
        .as_bytes()
        .to_vec(),
    };
    assert!(parse("head", target, target, &argv, &output, Some(&expected)).passed_original);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    /// Bind an affected worker failure to the one Cargo target with several case rows.
    #[test]
    fn affected_worker_baseline_identifies_the_failing_case_in_a_target() {
        let argv = ["cargo", "test", "-p", "pg-worker"].map(String::from);
        let cwd = Path::new(".");
        let output = Output {
            status: std::process::ExitStatus::from_raw(101 << 8),
            stderr: b"Running tests/process_crash.rs (target/debug/deps/process_crash-123abc)\n"
                .to_vec(),
            stdout: concat!(
                "running 3 tests\n",
                "test cases::first ... ok\n",
                "worker test timed out after 333.125s: process_crash-123abc::cases::stuck (deadline 333s)\n",
                "test cases::stuck ... FAILED\n",
                "test cases::last ... ok\n",
                "test result: FAILED. 2 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out\n",
            )
            .as_bytes()
            .to_vec(),
        };
        let result = parse("head", cwd, cwd, &argv, &output, None);
        assert_eq!(result.outcome, "failed");
        assert_eq!(result.test_count, Some(3));
        assert_eq!(
            result.failed_test,
            Some(FailedTest {
                package: "pg-worker".into(),
                binary: "process_crash".into(),
                test: "cases::stuck".into(),
            })
        );
    }

    /// A passing doctest phase must preserve the identity of a failing unit test.
    #[test]
    fn review_regression_baseline_failure_followed_by_doctests() {
        let output = Output {
            status: std::process::ExitStatus::from_raw(101 << 8),
            stdout: b"test tests::example ... FAILED\n\
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out\n\
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n"
                .to_vec(),
            stderr: b"     Running unittests src/lib.rs (target/debug/deps/fixture-a1b2)\n\
   Doc-tests fixture\n"
                .to_vec(),
        };
        let argv = ["cargo", "test", "-p", "fixture"].map(str::to_owned);
        let observed = parse("head", Path::new("."), Path::new("."), &argv, &output, None);
        assert_eq!(observed.outcome, "failed");
        assert_eq!(observed.failed_test.unwrap().test, "tests::example");
    }

    #[test]
    fn fixround_temporal_launcher_is_not_a_cargo_test_target() {
        let output = Output {
            status: std::process::ExitStatus::from_raw(101 << 8),
            stdout: b"test tests::example ... FAILED\n\
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out\n\
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n"
                .to_vec(),
            stderr: b"     Running `target/debug/ci-temporal -- cargo test -p fixture`\n\
     Running unittests src/lib.rs (target/debug/deps/fixture-a1b2)\n\
   Doc-tests fixture\n"
                .to_vec(),
        };
        let argv = ["ci-temporal", "--", "cargo", "test", "-p", "fixture"].map(str::to_owned);
        let result = parse("head", Path::new("."), Path::new("."), &argv, &output, None);
        assert_eq!(result.outcome, "failed");
        assert_eq!(result.failed_test.unwrap().test, "tests::example");
    }
}
