//! Walk the simple commands of a Bash input, following literal directory changes.
use crate::{
    shell_argv::{directory_builtin, scoped_invocation, DirectoryBuiltin, ShellTiming, RESERVED},
    shell_directory::ShellDirectories,
    shell_words::{command_steps, CommandStep},
};
use std::path::{Path, PathBuf};

/// One simple command as the shell would reach it.
pub(crate) struct Call<'a> {
    /// Assignments, reserved words and wrappers before the verb.
    pub prefix: &'a [String],
    pub verb: &'a str,
    /// Operands without redirection targets.
    pub args: &'a [String],
    pub cwd: Option<&'a Path>,
    /// A substitution follows and may add operands.
    pub split: bool,
}

/// Visit every command in order and return the first result of `visit`.
pub(crate) fn find<T>(
    command: &str,
    cwd: Option<&Path>,
    shell_time: ShellTiming,
    visit: &mut dyn FnMut(&Call<'_>) -> Option<T>,
) -> Option<T> {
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
            let assignments = Call {
                prefix: &words,
                verb: "",
                args: &[],
                cwd: None,
                split: false,
            };
            if let Some(found) = visit(&assignments) {
                return Some(found);
            }
            continue;
        };
        let args = command_operands(&words[at + 1..]);
        let split = matches!(steps.peek(), Some(CommandStep::Words(words)) if words == &["("]);
        if local {
            if let Some(action) = directory_builtin(verb, &args) {
                if in_pipeline {
                    directory.may_skip = true;
                    continue;
                }
                directory.conditional |= directory.may_skip;
                if branches || split {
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
        let call = Call {
            prefix: &words[..at],
            verb,
            args: &args,
            cwd: command_cwd.as_deref(),
            split,
        };
        if let Some(found) = visit(&call) {
            return Some(found);
        }
        if local && !in_pipeline && matches!(verb.as_str(), "eval" | "source" | ".") {
            directory.invalidate();
        }
    }
    None
}

/// Keep the directory on the successful path of an `&&` list.
#[derive(Clone)]
pub(crate) struct ShellDirectory {
    pub(crate) paths: ShellDirectories,
    may_skip: bool,
    conditional: bool,
}

impl ShellDirectory {
    /// Begin tracking the successful path of the shell with the caller's working directory.
    pub(crate) fn new(cwd: Option<PathBuf>) -> Self {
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
    pub(crate) fn apply(&mut self, action: DirectoryBuiltin<'_>) {
        if !self.paths.apply(action, |word| {
            (!word.contains(['~', '$', '*', '?', '[', '{'])).then(|| PathBuf::from(word))
        }) {
            self.invalidate();
        }
    }
}

/// A command-local directory override can also establish an absolute directory.
pub(crate) fn relative_directory(cwd: Option<&Path>, word: &str) -> Option<PathBuf> {
    let path = Path::new(word);
    if path.is_absolute() {
        Some(path.to_owned())
    } else {
        Some(cwd?.join(path))
    }
}

/// Drop redirection operators and their targets.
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
