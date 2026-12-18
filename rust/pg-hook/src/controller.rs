//! Route whole-suite Bash test commands away from a configured controller.
use crate::{
    shell_argv::{shell_scripts, verb_index},
    shell_words::{base, simple_commands},
};

/// Set only on the controller, to the registry id of its test host.
pub const TEST_HOST_ENV: &str = "PLANGRAPH_CONTROLLER_TEST_HOST";
/// Match the existing Bash hook's input limit while preserving the delegated input bytes.
pub const INPUT_LIMIT: u64 = 8 * 1024 * 1024;

/// Return the refusal and concrete remote command for a whole-suite Bash tool call.
pub fn refusal(payload: &[u8], host: &str) -> Option<String> {
    let input: serde_json::Value = serde_json::from_slice(payload).ok()?;
    let command = input["tool_input"]["command"].as_str()?;
    if input["tool_name"] != "Bash" {
        return None;
    }
    whole_suite(command, 0).map(|remote| {
        format!("guard-hook: whole-suite tests use the configured remote host. Run plangraph host-run --host {host} . {remote}")
    })
}

/// Reject a malformed registry id before using it in the remote command.
pub fn valid_test_host(host: &str) -> bool {
    let mut bytes = host.bytes();
    host.len() <= 32
        && bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Locate the first broad test invocation, including standard wrappers and shell command mode.
fn whole_suite(command: &str, depth: u8) -> Option<&'static str> {
    for words in simple_commands(command) {
        let (at, _) = verb_index(&words);
        let Some(verb) = words.get(at).map(|word| base(word)) else {
            continue;
        };
        let args = command_operands(&words[at + 1..]);
        let args = args.as_slice();
        if verb == "cargo" {
            if let Some(at) = args.windows(2).position(|pair| pair == ["nextest", "run"]) {
                if !cargo_filter(&args[at + 2..], true) {
                    return Some("cargo nextest run --manifest-path rust/Cargo.toml");
                }
            } else if args
                .iter()
                .position(|arg| arg == "test")
                .is_some_and(|at| !cargo_filter(&args[at + 1..], false))
            {
                return Some("cargo test --manifest-path rust/Cargo.toml");
            }
        }
        let pytest = if verb == "pytest" {
            Some(args)
        } else if verb.starts_with("python") {
            args.windows(2)
                .position(|pair| pair == ["-m", "pytest"])
                .map(|i| &args[i + 2..])
        } else {
            None
        };
        if pytest.is_some_and(|args| !pytest_filter(args)) {
            return Some("python3 -m pytest");
        }
        if depth < 3 {
            let nested = match verb {
                "bash" | "sh" | "zsh" | "dash" | "ksh" => shell_scripts(args)
                    .into_iter()
                    .find_map(|script| whole_suite(script, depth + 1)),
                "eval" => whole_suite(
                    &args.strip_prefix(&["--".into()]).unwrap_or(args).join(" "),
                    depth + 1,
                ),
                _ => None,
            };
            if let Some(remote) = nested {
                return Some(remote);
            }
        }
    }
    None
}

/// Ignore redirection targets when identifying test selectors.
fn command_operands(words: &[String]) -> Vec<String> {
    let mut words = words.iter();
    let mut operands = Vec::new();
    while let Some(word) = words.next() {
        if matches!(word.as_str(), "<" | ">") {
            words.next();
        } else {
            operands.push(word.clone());
        }
    }
    operands
}

/// Detect an explicit Cargo test target or name, ignoring values of build options.
fn cargo_filter(args: &[String], nextest: bool) -> bool {
    let separator = args
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(args.len());
    let options = args[..separator].iter();
    let all_packages = options
        .clone()
        .any(|arg| matches!(arg.as_str(), "--workspace" | "--all"));
    let mut options = options.map(String::as_str);
    while let Some(arg) = options.next() {
        if nextest {
            let expression = match arg {
                "-E" | "--filterset" | "--filter-expr" => options.next(),
                _ => arg
                    .strip_prefix("--filterset=")
                    .or_else(|| arg.strip_prefix("--filter-expr="))
                    .or_else(|| arg.strip_prefix("-E")),
            };
            if let Some(expression) = expression {
                if nextest_filter(expression) {
                    return true;
                }
                continue;
            }
        }
        if matches!(arg, "-p" | "--package") {
            if !all_packages {
                return true;
            }
            options.next();
            continue;
        }
        if arg.starts_with("--package=") || (arg.starts_with("-p") && arg.len() > 2) {
            if !all_packages {
                return true;
            }
            continue;
        }
        if matches!(arg, "--test" | "--bin" | "--example" | "--bench")
            || ["--test=", "--bin=", "--example=", "--bench="]
                .iter()
                .any(|flag| arg.starts_with(flag))
            || !arg.starts_with('-')
        {
            return true;
        }
        if matches!(
            arg,
            "-j" | "--jobs"
                | "--profile"
                | "--manifest-path"
                | "--target"
                | "--target-dir"
                | "--features"
                | "-F"
                | "--exclude"
                | "--config"
                | "-Z"
                | "--color"
                | "--message-format"
                | "--config-file"
                | "--cargo-profile"
                | "--status-level"
                | "--final-status-level"
                | "--failure-output"
                | "--success-output"
                | "--archive-file"
                | "--extract-to"
                | "--workspace-remap"
                | "--target-dir-remap"
                | "--binaries-metadata"
                | "--cargo-metadata"
                | "--test-threads"
                | "--retries"
                | "--partition"
                | "--run-ignored"
                | "--no-tests"
                | "--compile-target"
                | "--max-fail"
        ) {
            options.next();
        }
    }
    args.get(separator + 1..).is_some_and(binary_filter)
}

/// Only recognize standalone, positive nextest test-name selectors.
fn nextest_filter(expression: &str) -> bool {
    expression
        .trim()
        .strip_prefix("test(")
        .and_then(|name| name.strip_suffix(')'))
        .map(|name| name.trim().trim_start_matches(['=', '~']))
        .is_some_and(|name| {
            !name.is_empty()
                && name.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b':' | b'-' | b'.')
                })
        })
}

/// Identify a positive test-name filter in arguments forwarded to the test binary.
fn binary_filter(args: &[String]) -> bool {
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match arg {
            "--" => return args.any(|name| !name.is_empty()),
            "--skip" | "--test-threads" | "--shuffle-seed" | "--format" | "--color"
            | "--logfile" | "-Z" => {
                args.next();
            }
            name if !name.is_empty() && !name.starts_with('-') => return true,
            _ => {}
        }
    }
    false
}

/// Detect an explicit pytest path, node or marker selection.
fn pytest_filter(args: &[String]) -> bool {
    let mut options = true;
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        if options && arg == "--" {
            options = false;
        } else if options {
            if let Some(selector) = arg.strip_prefix("-k").or_else(|| arg.strip_prefix("-m")) {
                let value = if selector.is_empty() {
                    args.next()
                } else {
                    Some(selector)
                };
                if value.is_some_and(|value| !value.trim().is_empty() && !value.starts_with('-')) {
                    return true;
                }
                continue;
            }
            if matches!(
                arg,
                "-c" | "-o"
                    | "-p"
                    | "-n"
                    | "--override-ini"
                    | "--rootdir"
                    | "--ignore"
                    | "--ignore-glob"
                    | "--deselect"
                    | "--junitxml"
                    | "--junit-xml"
                    | "--log-file"
                    | "--basetemp"
                    | "--confcutdir"
                    | "--tb"
                    | "--capture"
                    | "--maxfail"
                    | "--dist"
                    | "--cov"
                    | "--cov-config"
                    | "--cov-report"
            ) {
                args.next();
                continue;
            }
        }
        if (!options || !arg.starts_with('-'))
            && (arg.ends_with(".py") || arg.contains("::") || arg.starts_with("tests/"))
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
#[path = "controller_tests.rs"]
mod tests;
