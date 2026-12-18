//! Route whole-suite Bash test commands away from a configured controller.
use crate::{
    shell_argv::{shell_scripts, verb_index},
    shell_words::{base, simple_commands},
};
use std::path::{Component, Path, PathBuf};

#[path = "controller_args.rs"]
mod args;
use args::{cargo_command, cargo_filter, Options, Word};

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
    let cwd = input["cwd"]
        .as_str()
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| ".".into());
    inspect_shell(command, &cwd, 0).map(|remote| {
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

#[cfg(test)]
fn whole_suite(command: &str, depth: u8) -> Option<&'static str> {
    inspect_shell(command, &std::env::current_dir().unwrap(), depth)
}

/// Locate the first broad invocation using the tool's working directory.
fn inspect_shell(command: &str, cwd: &Path, depth: u8) -> Option<&'static str> {
    for words in simple_commands(command) {
        let (at, _) = verb_index(&words);
        let Some(verb) = words.get(at) else {
            continue;
        };
        let args = command_operands(&words[at + 1..]);
        if let Some(remote) = inspect_command(verb, &args, cwd, depth) {
            return Some(remote);
        }
    }
    None
}

/// Identify Cargo, Python and pytest before looking through nested command wrappers.
fn inspect_command(verb: &str, args: &[String], cwd: &Path, depth: u8) -> Option<&'static str> {
    let verb = base(verb).trim_end_matches(".exe");
    match verb {
        "cargo" => cargo_command(args)
            .and_then(|(remote, args, nextest)| (!cargo_filter(args, nextest)).then_some(remote)),
        "pytest" | "py.test" => (!pytest_filter(args, cwd)).then_some("python3 -m pytest"),
        python
            if python.strip_prefix("python").is_some_and(|suffix| {
                suffix
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || byte == b'.')
            }) =>
        {
            python_pytest(args)
                .and_then(|args| (!pytest_filter(args, cwd)).then_some("python3 -m pytest"))
        }
        _ if depth >= 3 => None,
        "uv" => uv_run(args, cwd, depth + 1),
        "bash" | "sh" | "zsh" | "dash" | "ksh" => shell_scripts(args)
            .into_iter()
            .find_map(|script| inspect_shell(script, cwd, depth + 1)),
        "eval" => inspect_shell(
            &args.strip_prefix(&["--".into()]).unwrap_or(args).join(" "),
            cwd,
            depth + 1,
        ),
        _ => None,
    }
}

/// Inspect the interpreter's module flag before any script and its operands.
fn python_pytest(args: &[String]) -> Option<&[String]> {
    let mut options = Options::new(args);
    while let Some(word) =
        options.next(|flag| matches!(flag, "m" | "c" | "W" | "X" | "--check-hash-based-pycs"))
    {
        match word {
            Word::Flag("m", Some("pytest" | "py.test")) => return Some(options.rest),
            Word::Flag("m" | "c", _) | Word::Operand(_) => return None,
            _ => {}
        }
    }
    None
}

/// Consume options to uv itself and to its run subcommand before inspecting the command.
fn uv_run(args: &[String], cwd: &Path, depth: u8) -> Option<&'static str> {
    let mut options = Options::new(args);
    let mut cwd = cwd.to_path_buf();
    let (mut run, mut module) = (false, false);
    while let Some(word) = options.next(uv_value) {
        match word {
            Word::Flag("--directory", Some(dir)) => cwd.push(dir),
            Word::Flag("m" | "--module", None) => module = true,
            Word::Operand("run") if !run => run = true,
            Word::Operand(verb) if run => {
                let verb = if verb == "--" { options.pop()? } else { verb };
                if module && !matches!(verb, "pytest" | "py.test") {
                    return None;
                }
                return inspect_command(verb, options.rest, &cwd, depth);
            }
            Word::Operand(_) => return None,
            _ => {}
        }
    }
    None
}

/// Options whose following operand belongs to uv, rather than to the wrapped command.
fn uv_value(flag: &str) -> bool {
    matches!(
        flag,
        "w" | "i"
            | "f"
            | "P"
            | "C"
            | "p"
            | "--extra"
            | "--no-extra"
            | "--group"
            | "--no-group"
            | "--only-group"
            | "--env-file"
            | "--with"
            | "--with-editable"
            | "--with-requirements"
            | "--package"
            | "--python-platform"
            | "--index"
            | "--default-index"
            | "--index-url"
            | "--extra-index-url"
            | "--find-links"
            | "--index-strategy"
            | "--keyring-provider"
            | "--upgrade-package"
            | "--resolution"
            | "--prerelease"
            | "--fork-strategy"
            | "--exclude-newer"
            | "--exclude-newer-package"
            | "--reinstall-package"
            | "--link-mode"
            | "--config-setting"
            | "--config-settings-package"
            | "--no-build-isolation-package"
            | "--no-build-package"
            | "--no-binary-package"
            | "--cache-dir"
            | "--refresh-package"
            | "--python"
            | "--color"
            | "--allow-insecure-host"
            | "--directory"
            | "--project"
            | "--config-file"
    )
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

/// Detect an explicit pytest path, node or marker selection.
fn pytest_filter(args: &[String], cwd: &Path) -> bool {
    let cwd = resolve_path(cwd);
    let root = cwd
        .ancestors()
        .find(|ancestor| ancestor.join(".git").exists())
        .unwrap_or(&cwd);
    let suite = resolve_path(&root.join("tests"));
    let (mut broad, mut targeted) = (false, false);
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
        if !options || !arg.starts_with('-') {
            let operand = arg.split_once("::").map_or(arg, |(path, _)| path);
            let path = resolve_path(&cwd.join(operand));
            broad |= suite.starts_with(&path);
            targeted |= path.starts_with(&suite)
                || path.starts_with(root) && path.exists()
                || operand.ends_with(".py");
        }
    }
    targeted && !broad
}

/// Resolve symlinks for real paths and normalize relative components for planned paths.
fn resolve_path(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| {
        let mut resolved = PathBuf::new();
        for component in path.components() {
            match component {
                Component::ParentDir => {
                    resolved.pop();
                }
                Component::CurDir => {}
                other => resolved.push(other.as_os_str()),
            }
        }
        resolved
    })
}

#[cfg(test)]
#[path = "controller_tests.rs"]
mod tests;
