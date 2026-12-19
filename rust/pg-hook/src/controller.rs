//! Route whole-suite Bash test commands away from a configured controller.
use crate::{
    shell_argv::{
        directory_builtin, scoped_invocation, shell_scripts, shell_time_modes, DirectoryBuiltin,
        ShellTiming, RESERVED,
    },
    shell_directory::ShellDirectories,
    shell_words::{base, command_steps, CommandStep},
};
use std::path::{Path, PathBuf};

#[path = "controller_args.rs"]
mod args;
#[path = "controller_pytest.rs"]
mod pytest;
use args::{cargo_command, cargo_filter, python_pytest, Options, Word};
use pytest::pytest_filter;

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
    inspect_shell(command, Some(&cwd), 0, ShellTiming::Bash).map(|remote| {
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
    inspect_shell(
        command,
        std::env::current_dir().ok().as_deref(),
        depth,
        ShellTiming::Bash,
    )
}

/// Locate the first broad invocation using the tool's working directory.
fn inspect_shell(
    command: &str,
    cwd: Option<&Path>,
    depth: u8,
    shell_time: ShellTiming,
) -> Option<&'static str> {
    let steps = command_steps(command, shell_time);
    let branches = steps.iter().any(|step| match step {
        CommandStep::Branch => true,
        CommandStep::Words(words) => words.first().is_some_and(|word| {
            RESERVED.contains(&word.as_str()) || matches!(word.as_str(), "case" | "for" | "select")
        }),
        _ => false,
    });
    let mut directory = ShellDirectory::new(cwd.map(Path::to_owned));
    let mut scopes = Vec::new();
    let mut steps = steps.into_iter().peekable();
    let (mut piped, mut continuation, mut timed) = (false, false, 0);
    while let Some(step) = steps.next() {
        let words = match step {
            CommandStep::Words(words) => words,
            CommandStep::ShellTime(end) => {
                timed = end;
                continue;
            }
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
        let timed = std::mem::take(&mut timed);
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
        let (at, local, overrides) = scoped_invocation(&words, timed);
        let Some(verb) = words.get(at) else {
            continue;
        };
        let args = command_operands(&words[at + 1..]);
        if local {
            if let Some(action) = directory_builtin(verb, &args) {
                if in_pipeline {
                    directory.may_skip = true;
                    continue;
                }
                directory.conditional |= directory.may_skip;
                let expanded =
                    matches!(steps.peek(), Some(CommandStep::Words(words)) if words == &["("]);
                if branches || expanded {
                    directory.invalidate();
                } else {
                    directory.apply(action);
                }
                directory.may_skip |= directory.paths.cwd().is_none();
                continue;
            }
        }
        directory.may_skip = true;
        let command_cwd = overrides
            .into_iter()
            .fold(directory.paths.cwd().map(Path::to_owned), |cwd, path| {
                relative_directory(cwd.as_deref(), path)
            });
        if let Some(remote) =
            inspect_command(verb, &args, command_cwd.as_deref(), depth, shell_time)
        {
            return Some(remote);
        }
        if local && !in_pipeline && matches!(verb.as_str(), "eval" | "source" | ".") {
            directory.invalidate();
        }
    }
    None
}

/// Keep the directory on the successful path of an `&&` list.
#[derive(Clone)]
struct ShellDirectory {
    paths: ShellDirectories,
    may_skip: bool,
    conditional: bool,
}

impl ShellDirectory {
    /// Begin tracking the successful path of the shell with the caller's working directory.
    fn new(cwd: Option<PathBuf>) -> Self {
        Self {
            paths: ShellDirectories::new(cwd),
            may_skip: false,
            conditional: false,
        }
    }

    /// The next list can run even if an earlier command prevented a directory change.
    fn end_list(&mut self) {
        if self.conditional {
            self.invalidate();
        }
        self.may_skip = false;
        self.conditional = false;
    }

    /// Unsupported state-changing commands leave subsequent relative locations uncertain.
    fn invalidate(&mut self) {
        self.paths.invalidate();
    }

    /// Track literal stack operations while the shell directory remains known.
    fn apply(&mut self, action: DirectoryBuiltin<'_>) {
        if !self.paths.apply(action, |word| {
            (!word.contains(['~', '$', '*', '?', '[', '{'])).then(|| PathBuf::from(word))
        }) {
            self.invalidate();
        }
    }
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
    shell_time: ShellTiming,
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
        "uv" => uv_run(args, cwd, depth + 1, shell_time),
        "bash" | "sh" | "zsh" | "dash" | "ksh" => {
            shell_scripts(args).into_iter().find_map(|script| {
                shell_time_modes(verb)
                    .iter()
                    .find_map(|&timing| inspect_shell(script, cwd, depth + 1, timing))
            })
        }
        "eval" => inspect_shell(
            &args.strip_prefix(&["--".into()]).unwrap_or(args).join(" "),
            cwd,
            depth + 1,
            shell_time,
        ),
        _ => None,
    }
}

/// Consume options to uv itself and to its run subcommand before inspecting the command.
fn uv_run(
    args: &[String],
    cwd: Option<&Path>,
    depth: u8,
    shell_time: ShellTiming,
) -> Option<&'static str> {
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
                return inspect_command(verb, options.rest, cwd.as_deref(), depth, shell_time);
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
            | "--config-settings"
            | "--config-settings-package"
            | "--no-build-isolation-package"
            | "--no-build-package"
            | "--no-binary-package"
            | "--cache-dir"
            | "--refresh-package"
            | "--python"
            | "--color"
            | "--allow-insecure-host"
            | "--trusted-host"
            | "--tls-ca-store"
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

#[cfg(test)]
#[path = "controller_tests.rs"]
mod tests;
