//! Interpret pytest selectors using core and repository plugin option arity.
use super::args::{Options, Word};
use crate::shell_argv::normalize_path;
use std::path::{Path, PathBuf};

/// Detect an explicit pytest path, node or marker selection.
pub(super) fn pytest_filter(args: &[String], cwd: Option<&Path>) -> bool {
    let cwd = cwd.map(resolve_path);
    let root = cwd.as_deref().map(|cwd| {
        cwd.ancestors()
            .find(|ancestor| ancestor.join(".git").exists())
            .unwrap_or(cwd)
    });
    let suite = root.map(|root| resolve_path(&root.join("tests")));
    let (mut broad, mut targeted) = (false, false);
    let (mut positional, mut ambiguous) = (false, false);
    let mut options = Options::new(args);
    while let Some(word) = if positional {
        options.pop().map(Word::Operand)
    } else {
        options.next_with_optional(pytest_value, pytest_optional_value)
    } {
        match word {
            Word::Operand("--") if !positional => {
                positional = true;
                ambiguous = false;
            }
            Word::Flag("k" | "m", Some(selector))
                if !selector.trim().is_empty() && !selector.starts_with('-') =>
            {
                return true
            }
            Word::Flag(flag, _) => {
                ambiguous =
                    !pytest_value(flag) && !pytest_optional_value(flag) && !pytest_switch(flag)
            }
            Word::Operand(arg) if !ambiguous => {
                let (Some(cwd), Some(root), Some(suite)) = (&cwd, root, &suite) else {
                    continue;
                };
                let operand = arg.split_once("::").map_or(arg, |(path, _)| path);
                let path = resolve_path(&cwd.join(operand));
                broad |= suite.starts_with(&path);
                targeted |= path.starts_with(suite)
                    || path.starts_with(root) && path.exists()
                    || operand.ends_with(".py");
            }
            _ => {}
        }
    }
    targeted && !broad
}

/// Resolve symlinks for real paths and normalize relative components for planned paths.
fn resolve_path(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| normalize_path(path))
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
            | "--base-url"
            | "--browser"
            | "--browser-channel"
            | "--device"
            | "--output"
            | "--playwright-debug"
            | "--screenshot"
            | "--slowmo"
            | "--tracing"
            | "--video"
    )
}

/// Core and repository plugin options that accept an optional value.
fn pytest_optional_value(flag: &str) -> bool {
    matches!(flag, "--cache-show" | "--debug" | "--cov")
}

/// Known switches let the following positional word serve as a selector.
pub(super) fn pytest_switch(flag: &str) -> bool {
    matches!(
        flag,
        "q" | "v"
            | "x"
            | "s"
            | "l"
            | "h"
            | "V"
            | "f"
            | "d"
            | "--quiet"
            | "--verbose"
            | "--exitfirst"
            | "--showlocals"
            | "--no-showlocals"
            | "--collect-only"
            | "--co"
            | "--pyargs"
            | "--help"
            | "--version"
            | "--strict"
            | "--strict-markers"
            | "--strict-config"
            | "--disable-warnings"
            | "--disable-pytest-warnings"
            | "--full-trace"
            | "--setup-only"
            | "--setup-show"
            | "--setup-plan"
            | "--noconftest"
            | "--continue-on-collection-errors"
            | "--keep-duplicates"
            | "--doctest-modules"
            | "--doctest-continue-on-failure"
            | "--doctest-ignore-import-errors"
            | "--fixtures"
            | "--funcargs"
            | "--fixtures-per-test"
            | "--trace"
            | "--pdb"
            | "--sw"
            | "--stepwise"
            | "--sw-skip"
            | "--stepwise-skip"
            | "--lf"
            | "--last-failed"
            | "--ff"
            | "--failed-first"
            | "--nf"
            | "--new-first"
            | "--cache-clear"
            | "--no-cov"
            | "--no-cov-on-fail"
            | "--cov-append"
            | "--distload"
            | "--txpopen"
            | "--looponfail"
            | "--headed"
            | "--full-page-screenshot"
            | "--randomly-dont-reorganize"
            | "--randomly-dont-reset-seed"
            | "--markers"
            | "--runxfail"
            | "--sw-reset"
            | "--stepwise-reset"
            | "--no-header"
            | "--no-summary"
            | "--no-fold-skipped"
            | "--force-short-summary"
            | "--xfail-tb"
            | "--collect-in-virtualenv"
            | "--disable-plugin-autoload"
            | "--trace-config"
            | "--logfire"
            | "--no-logfire"
            | "--logfire-trace-phases"
            | "--timeout-disable-debugger-detection"
            | "--cov-reset"
            | "--cov-branch"
            | "--loadscope-reorder"
            | "--no-loadscope-reorder"
    )
}
