//! Parse tool options before identifying a subcommand or an explicit test filter.

pub(super) enum Word<'a> {
    Operand(&'a str),
    Flag(&'a str, Option<&'a str>),
}

/// Keep short clusters intact until the first value-taking flag consumes their tail.
pub(super) struct Options<'a> {
    pub(super) rest: &'a [String],
    cluster: &'a str,
}

impl<'a> Options<'a> {
    pub(super) fn new(rest: &'a [String]) -> Self {
        Self { rest, cluster: "" }
    }

    /// Return one flag and its value, or one positional operand.
    pub(super) fn next(&mut self, takes_value: fn(&str) -> bool) -> Option<Word<'a>> {
        if self.cluster.is_empty() {
            let word = self.pop()?;
            if let Some(long) = word.strip_prefix("--").filter(|long| !long.is_empty()) {
                if let Some((flag, value)) = long.split_once('=') {
                    return Some(Word::Flag(&word[..flag.len() + 2], Some(value)));
                }
                let value = takes_value(word).then(|| self.pop()).flatten();
                return Some(Word::Flag(word, value));
            }
            let Some(cluster) = word
                .strip_prefix('-')
                .filter(|part| !part.is_empty() && *part != "-")
            else {
                return Some(Word::Operand(word));
            };
            self.cluster = cluster;
        }
        let (flag, tail) = self
            .cluster
            .split_at(self.cluster.chars().next()?.len_utf8());
        self.cluster = tail;
        let value = if takes_value(flag) {
            let attached = std::mem::take(&mut self.cluster);
            if attached.is_empty() {
                self.pop()
            } else {
                Some(attached)
            }
        } else {
            None
        };
        Some(Word::Flag(flag, value))
    }

    pub(super) fn pop(&mut self) -> Option<&'a str> {
        let (word, rest) = self.rest.split_first()?;
        self.rest = rest;
        Some(word)
    }
}

/// Options allowed before Cargo's command, including the toolchain and global settings.
fn cargo_global_value(flag: &str) -> bool {
    matches!(flag, "C" | "Z" | "--color" | "--config")
}

/// Identify the Cargo command at the first operand after the global options.
pub(super) fn cargo_command(args: &[String]) -> Option<(&'static str, &[String], bool)> {
    let mut options = Options::new(args);
    if args.first().is_some_and(|arg| arg.starts_with('+')) {
        options.pop();
    }
    let command = loop {
        if let Word::Operand(name) = options.next(cargo_global_value)? {
            break name;
        }
    };
    match command {
        "test" | "t" => Some((
            "cargo test --manifest-path rust/Cargo.toml",
            options.rest,
            false,
        )),
        "nextest" => loop {
            if let Word::Operand(name) = options.next(cargo_value)? {
                return matches!(name, "run" | "r").then_some((
                    "cargo nextest run --manifest-path rust/Cargo.toml",
                    options.rest,
                    true,
                ));
            }
        },
        _ => None,
    }
}

/// Cargo and nextest share selectors and many build options. Consume the values of both.
fn cargo_value(flag: &str) -> bool {
    cargo_global_value(flag)
        || matches!(
            flag,
            "p" | "E"
                | "F"
                | "j"
                | "m"
                | "P"
                | "R"
                | "--package"
                | "--filterset"
                | "--filter-expr"
                | "--test"
                | "--bin"
                | "--example"
                | "--bench"
                | "--jobs"
                | "--build-jobs"
                | "--profile"
                | "--manifest-path"
                | "--target"
                | "--target-dir"
                | "--features"
                | "--exclude"
                | "--message-format"
                | "--message-format-version"
                | "--cargo-message-format"
                | "--config-file"
                | "--tool-config-file"
                | "--user-config-file"
                | "--cargo-profile"
                | "--status-level"
                | "--final-status-level"
                | "--failure-output"
                | "--success-output"
                | "--archive-file"
                | "--archive-format"
                | "--extract-to"
                | "--workspace-remap"
                | "--target-dir-remap"
                | "--build-dir-remap"
                | "--binaries-metadata"
                | "--cargo-metadata"
                | "--test-threads"
                | "--retries"
                | "--partition"
                | "--platform-filter"
                | "--run-ignored"
                | "--no-tests"
                | "--compile-target"
                | "--max-fail"
                | "--rerun"
                | "--flaky-result"
                | "--debugger"
                | "--tracer"
                | "--stress-count"
                | "--stress-duration"
                | "--show-progress"
                | "--max-progress-running"
        )
}

/// Recognize value-free options so an unrecognized option cannot turn its value into a filter.
fn cargo_switch(flag: &str) -> bool {
    matches!(
        flag,
        "q" | "v"
            | "r"
            | "h"
            | "--quiet"
            | "--verbose"
            | "--release"
            | "--help"
            | "--workspace"
            | "--all"
            | "--lib"
            | "--bins"
            | "--examples"
            | "--tests"
            | "--benches"
            | "--all-targets"
            | "--doc"
            | "--all-features"
            | "--no-default-features"
            | "--unit-graph"
            | "--timings"
            | "--frozen"
            | "--locked"
            | "--offline"
            | "--keep-going"
            | "--ignore-rust-version"
            | "--future-incompat-report"
            | "--no-run"
            | "--no-fail-fast"
            | "--fail-fast"
            | "--ff"
            | "--nff"
            | "--no-capture"
            | "--no-pager"
            | "--cargo-quiet"
            | "--cargo-verbose"
            | "--ignore-default-filter"
            | "--hide-progress-bar"
            | "--no-input-handler"
            | "--no-output-indent"
            | "--extract-overwrite"
            | "--persist-extract-tempdir"
            | "--override-version-check"
    )
}

/// Detect explicit test selections without treating a build-option value as a test name.
pub(super) fn cargo_filter(args: &[String], nextest: bool) -> bool {
    let separator = args
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(args.len());
    let mut options = Options::new(&args[..separator]);
    let (mut workspace, mut package, mut ambiguous) = (false, false, false);
    while let Some(word) = options.next(cargo_value) {
        match word {
            Word::Operand(name) if !ambiguous && !name.is_empty() => return true,
            Word::Flag("--workspace" | "--all", None) => workspace = true,
            Word::Flag("p" | "--package", Some(value)) => {
                package |= !value.is_empty() && !value.starts_with('-')
            }
            Word::Flag("--test" | "--bin" | "--example" | "--bench", Some(name))
                if !name.is_empty() && !name.starts_with('-') =>
            {
                return true
            }
            Word::Flag("E" | "--filterset" | "--filter-expr", Some(expression))
                if nextest && nextest_filter(expression) =>
            {
                return true
            }
            Word::Flag(flag, None) if !cargo_value(flag) && !cargo_switch(flag) => ambiguous = true,
            _ => {}
        }
    }
    (package && !workspace) || args.get(separator + 1..).is_some_and(binary_filter)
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

/// Pytest core and repository plugin options that consume an operand.
pub(super) fn pytest_value(flag: &str) -> bool {
    matches!(
        flag,
        "k" | "m"
            | "c"
            | "o"
            | "p"
            | "n"
            | "r"
            | "W"
            | "--config-file"
            | "--override-ini"
            | "--rootdir"
            | "--ignore"
            | "--ignore-glob"
            | "--deselect"
            | "--junitxml"
            | "--junit-xml"
            | "--junit-prefix"
            | "--basetemp"
            | "--confcutdir"
            | "--tb"
            | "--capture"
            | "--maxfail"
            | "--pdbcls"
            | "--cache-show"
            | "--lfnf"
            | "--last-failed-no-failures"
            | "--durations"
            | "--durations-min"
            | "--verbosity"
            | "--report-chars"
            | "--show-capture"
            | "--color"
            | "--code-highlight"
            | "--pastebin"
            | "--pythonwarnings"
            | "--max-warnings"
            | "--import-mode"
            | "--doctest-report"
            | "--doctest-glob"
            | "--debug"
            | "--assert"
            | "--log-level"
            | "--log-format"
            | "--log-date-format"
            | "--log-cli-level"
            | "--log-cli-format"
            | "--log-cli-date-format"
            | "--log-file"
            | "--log-file-mode"
            | "--log-file-level"
            | "--log-file-format"
            | "--log-file-date-format"
            | "--log-auto-indent"
            | "--log-disable"
            | "--timeout"
            | "--timeout_method"
            | "--timeout-method"
            | "--session-timeout"
            | "--randomly-seed"
            | "--anyio-mode"
            | "--logfire-service-name"
            | "--cov"
            | "--cov-config"
            | "--cov-report"
            | "--cov-fail-under"
            | "--cov-precision"
            | "--cov-context"
            | "--numprocesses"
            | "--maxprocesses"
            | "--max-worker-restart"
            | "--dist"
            | "--tx"
            | "--px"
            | "--rsyncdir"
            | "--rsyncignore"
            | "--testrunuid"
            | "--maxschedchunk"
    )
}
