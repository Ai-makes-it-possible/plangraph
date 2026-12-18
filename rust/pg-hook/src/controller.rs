//! Route whole-suite Bash test commands away from a configured controller.
use crate::{
    shell_argv::{cd_arguments, invocation, normalize_path, shell_scripts, RESERVED},
    shell_words::{base, command_steps, CommandStep},
};
use std::path::{Path, PathBuf};

#[path = "controller_args.rs"]
mod args;
use args::{cargo_command, cargo_filter, pytest_value, Options, Word};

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
    inspect_shell(command, Some(&cwd), 0).map(|remote| {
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
    inspect_shell(command, std::env::current_dir().ok().as_deref(), depth)
}

/// Locate the first broad invocation using the tool's working directory.
fn inspect_shell(command: &str, cwd: Option<&Path>, depth: u8) -> Option<&'static str> {
    let steps = command_steps(command);
    let branches = steps.iter().any(|step| match step {
        CommandStep::Branch => true,
        CommandStep::Words(words) => words.first().is_some_and(|word| {
            RESERVED.contains(&word.as_str()) || matches!(word.as_str(), "case" | "for" | "select")
        }),
        _ => false,
    });
    let mut directory = ShellDirectory {
        cwd: cwd.map(Path::to_owned),
        ..Default::default()
    };
    let mut scopes = Vec::new();
    let mut steps = steps.into_iter().peekable();
    let (mut piped, mut continuation) = (false, false);
    while let Some(step) = steps.next() {
        let words = match step {
            CommandStep::Words(words) => words,
            CommandStep::OnSuccess => {
                continuation = true;
                continue;
            }
            CommandStep::Pipeline => {
                piped = true;
                continuation = true;
                continue;
            }
            CommandStep::Sequence => {
                if !continuation {
                    directory.end_list();
                }
                continue;
            }
            _ => continue,
        };
        continuation = false;
        let in_pipeline =
            std::mem::take(&mut piped) || matches!(steps.peek(), Some(CommandStep::Pipeline));
        match words.as_slice() {
            [marker] if marker == "(" => {
                scopes.push(directory.clone());
                directory.may_skip = false;
                directory.conditional = false;
                continue;
            }
            [marker] if marker == ")" => {
                if let Some(outer) = scopes.pop() {
                    directory = outer;
                }
                directory.may_skip = true;
                continue;
            }
            _ => {}
        }
        let (at, local, overrides) = invocation(&words);
        let Some(verb) = words.get(at) else {
            continue;
        };
        let args = command_operands(&words[at + 1..]);
        if verb == "cd" && local {
            if in_pipeline {
                directory.may_skip = true;
                continue;
            }
            directory.conditional |= directory.may_skip;
            let expanded =
                matches!(steps.peek(), Some(CommandStep::Words(words)) if words == &["("]);
            directory.cwd = (!branches && !expanded)
                .then(|| cd_destination(&args, directory.cwd.as_deref()))
                .flatten();
            directory.may_skip |= directory.cwd.is_none();
            continue;
        }
        directory.may_skip = true;
        let command_cwd = overrides
            .into_iter()
            .fold(directory.cwd.clone(), |cwd, path| {
                relative_directory(cwd.as_deref(), path)
            });
        if let Some(remote) = inspect_command(verb, &args, command_cwd.as_deref(), depth) {
            return Some(remote);
        }
    }
    None
}

/// Keep the directory on the successful path of an `&&` list.
#[derive(Clone, Default)]
struct ShellDirectory {
    cwd: Option<PathBuf>,
    may_skip: bool,
    conditional: bool,
}

impl ShellDirectory {
    /// The next list can run even if an earlier command prevented a directory change.
    fn end_list(&mut self) {
        if self.conditional {
            self.cwd = None;
        }
        self.may_skip = false;
        self.conditional = false;
    }
}

/// Resolve a literal local cd, applying its last logical or physical directory option.
fn cd_destination(args: &[String], cwd: Option<&Path>) -> Option<PathBuf> {
    let (word, physical) = cd_arguments(args)?;
    if word == "-" || word.contains(['~', '$', '*', '?', '[', '{']) {
        return None;
    }
    let path = relative_directory(cwd, word)?;
    let path = if physical {
        path.canonicalize().ok()?
    } else {
        normalize_path(&path)
    };
    path.is_dir().then_some(path)
}

/// A command-local directory override can also establish an absolute directory.
fn relative_directory(cwd: Option<&Path>, word: &str) -> Option<PathBuf> {
    let path = Path::new(word);
    if path.is_absolute() {
        Some(path.to_owned())
    } else {
        Some(cwd?.join(path))
    }
}

/// Identify Cargo, Python and pytest before looking through nested command wrappers.
fn inspect_command(
    verb: &str,
    args: &[String],
    cwd: Option<&Path>,
    depth: u8,
) -> Option<&'static str> {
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
fn uv_run(args: &[String], cwd: Option<&Path>, depth: u8) -> Option<&'static str> {
    let mut options = Options::new(args);
    let mut cwd = cwd.map(Path::to_owned);
    let (mut run, mut module) = (false, false);
    while let Some(word) = options.next(uv_value) {
        match word {
            Word::Flag("--directory", Some(dir)) => cwd = relative_directory(cwd.as_deref(), dir),
            Word::Flag("m" | "--module", None) => module = true,
            Word::Operand("run") if !run => run = true,
            Word::Operand(verb) if run => {
                let verb = if verb == "--" { options.pop()? } else { verb };
                if module && !matches!(verb, "pytest" | "py.test") {
                    return None;
                }
                return inspect_command(verb, options.rest, cwd.as_deref(), depth);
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
            | "--no-editable-package"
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
            | "--upgrade-group"
            | "--resolution"
            | "--prerelease"
            | "--prerelease-package"
            | "--fork-strategy"
            | "--exclude-newer"
            | "--exclude-newer-package"
            | "--no-sources-package"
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
fn pytest_filter(args: &[String], cwd: Option<&Path>) -> bool {
    let cwd = cwd.map(resolve_path);
    let root = cwd.as_deref().map(|cwd| {
        cwd.ancestors()
            .find(|ancestor| ancestor.join(".git").exists())
            .unwrap_or(cwd)
    });
    let suite = root.map(|root| resolve_path(&root.join("tests")));
    let (mut broad, mut targeted) = (false, false);
    let mut positional = false;
    let mut options = Options::new(args);
    while let Some(word) = if positional {
        options.pop().map(Word::Operand)
    } else {
        options.next(pytest_value)
    } {
        match word {
            Word::Operand("--") if !positional => positional = true,
            Word::Flag("k" | "m", Some(selector))
                if !selector.trim().is_empty() && !selector.starts_with('-') =>
            {
                return true
            }
            Word::Operand(arg) => {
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

#[cfg(test)]
#[path = "controller_tests.rs"]
mod tests;
