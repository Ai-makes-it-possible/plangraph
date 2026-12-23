//! Walk the simple commands of a shell text, following its directory and exported settings.
use super::git::{self, Call, Effect};
use crate::{
    shell_argv::{directory_builtin, scoped_invocation, shell_scripts, ShellTiming},
    shell_directory::ShellDirectories,
    shell_words::{base, command_steps, simple_commands, CommandStep},
};
use std::path::{Path, PathBuf};

/// Nested shells deeper than this are not read.
const DEPTH: u8 = 4;

/// The first refused push of a command run in `cwd`.
pub(super) fn inspect(command: &str, cwd: Option<PathBuf>) -> Option<String> {
    walk(command, cwd.clone(), None, 0).or_else(|| {
        here_documents(command)
            .into_iter()
            .find_map(|script| walk(&script, cwd.clone(), None, 1))
    })
}

/// A program that runs the script it is given.
fn is_shell(verb: &str) -> bool {
    matches!(verb, "bash" | "sh" | "zsh" | "dash" | "ksh")
}

/// The bodies of the here-documents on a line that runs a shell, which reads them as a script.
fn here_documents(command: &str) -> Vec<String> {
    let mut lines = command.lines();
    let mut scripts = Vec::new();
    while let Some(line) = lines.next() {
        let Some((_, tail)) = line.split_once("<<") else {
            continue;
        };
        let end: String = tail
            .trim_start_matches('-')
            .trim_start()
            .trim_start_matches(['\'', '"', '\\'])
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if tail.starts_with('<') || end.is_empty() {
            continue;
        }
        let body: Vec<_> = lines
            .by_ref()
            .take_while(|line| line.trim_start_matches('\t') != end)
            .collect();
        let runs_a_shell = simple_commands(line).iter().any(|words| {
            let at = scoped_invocation(words, 0).0;
            words.get(at).is_some_and(|verb| is_shell(base(verb)))
        });
        if runs_a_shell {
            scripts.push(body.join("\n"));
        }
    }
    scripts
}

/// Read one shell text; `inherited` is a skip that its surroundings already set up.
pub(super) fn walk(
    command: &str,
    cwd: Option<PathBuf>,
    inherited: Option<&'static str>,
    depth: u8,
) -> Option<String> {
    if depth > DEPTH {
        return None;
    }
    let mut directory = ShellDirectories::new(cwd);
    let mut scopes = Vec::new();
    let mut exported = inherited;
    let mut timed = 0;
    for step in joined(command_steps(command, ShellTiming::Bash)) {
        let words = match step {
            CommandStep::Words(words) => words,
            CommandStep::ShellTime(end) => {
                timed = end;
                continue;
            }
            _ => continue,
        };
        let timed = std::mem::take(&mut timed);
        if words == ["("] {
            scopes.push(directory.clone());
            continue;
        }
        if words == [")"] {
            directory = scopes.pop().unwrap_or(directory);
            continue;
        }
        let (at, local, overrides) = scoped_invocation(&words, timed);
        let prefix = words[..at].iter().find_map(|word| setting(word));
        let Some(verb) = words.get(at) else {
            // A bare assignment can change a variable that is already exported.
            exported = exported.or(prefix);
            continue;
        };
        let args = operands(&words[at + 1..]);
        if local {
            if let Some(action) = directory_builtin(verb, &args) {
                if !directory.apply(action, literal) {
                    directory.invalidate();
                }
                continue;
            }
        }
        let cwd = overrides
            .into_iter()
            .fold(directory.cwd().map(Path::to_owned), |cwd, path| {
                join(cwd.as_deref(), path)
            });
        let skip = prefix.or(exported);
        let refusal = match base(verb) {
            "export" | "declare" | "typeset" => {
                exported = exported.or_else(|| args.iter().find_map(|word| setting(word)));
                None
            }
            "git" | "git.exe" => {
                let call = Call {
                    cwd,
                    skip,
                    piped_arguments: words[..at].iter().any(|word| base(word) == "xargs"),
                    depth,
                };
                match git::inspect(&args, &call) {
                    Effect::Refuse(reason) => Some(reason),
                    Effect::Skip(how) => {
                        exported = exported.or(Some(how));
                        None
                    }
                    Effect::None => None,
                }
            }
            shell if is_shell(shell) => {
                // A here-string arrives as the target of a redirection; a file name does no harm.
                let redirected = words
                    .windows(2)
                    .filter(|pair| pair[0] == ">")
                    .map(|pair| pair[1].as_str());
                shell_scripts(&args)
                    .into_iter()
                    .chain(redirected)
                    .find_map(|script| walk(script, cwd.clone(), skip, depth + 1))
            }
            "eval" => walk(&args.join(" "), cwd, skip, depth + 1),
            _ => None,
        };
        if refusal.is_some() {
            return refusal;
        }
    }
    None
}

/// Give a command back the words that follow a substitution inside it. The substitution itself
/// stands in it as `$()`, a word the command does not spell out.
fn joined(steps: Vec<CommandStep>) -> Vec<CommandStep> {
    let mut out: Vec<CommandStep> = Vec::new();
    let mut open: Vec<Option<usize>> = Vec::new();
    let mut resume = None;
    for step in steps {
        let CommandStep::Words(words) = step else {
            resume = None;
            out.push(step);
            continue;
        };
        if words == ["("] {
            let owner = resume.take().or(match out.last() {
                Some(CommandStep::Words(previous)) if previous != &["("] && previous != &[")"] => {
                    Some(out.len() - 1)
                }
                _ => None,
            });
            if let Some(CommandStep::Words(command)) = owner.and_then(|at| out.get_mut(at)) {
                command.push("$()".into());
            }
            open.push(owner);
        } else if words == [")"] {
            resume = open.pop().flatten();
        } else if let Some(CommandStep::Words(command)) = resume.and_then(|at| out.get_mut(at)) {
            command.extend(words);
            continue;
        }
        out.push(CommandStep::Words(words));
    }
    out
}

/// The skip of the checks that one `NAME=value` assignment sets up.
fn setting(word: &str) -> Option<&'static str> {
    let (name, value) = word.split_once('=')?;
    let lower = value.to_ascii_lowercase();
    let unread = value.contains(['$', '`']);
    let hooks = match name {
        "GIT_CONFIG_GLOBAL" | "GIT_CONFIG_SYSTEM" => true,
        "GIT_CONFIG_PARAMETERS" => unread || lower.contains("core.hookspath"),
        _ if name.starts_with("GIT_CONFIG_KEY_") => unread || lower == "core.hookspath",
        "PREFLIGHT_SKIP" => return (unread || value == "1").then_some("PREFLIGHT_SKIP"),
        _ => false,
    };
    hooks.then_some("a core.hooksPath override")
}

/// A command's words without its redirections and their targets.
fn operands(words: &[String]) -> Vec<String> {
    let mut words = words.iter();
    let mut operands = Vec::new();
    while let Some(word) = words.next() {
        if matches!(word.as_str(), "<" | ">") {
            words.next();
        } else if !word.is_empty() {
            operands.push(word.clone());
        }
    }
    operands
}

/// A directory the command spells out.
fn literal(word: &str) -> Option<PathBuf> {
    (!word.contains(['~', '$', '`', '*', '?', '[', '{'])).then(|| PathBuf::from(word))
}

/// The directory `word` names from `cwd`, when both are known.
pub(super) fn join(cwd: Option<&Path>, word: &str) -> Option<PathBuf> {
    let path = literal(word)?;
    if path.is_absolute() {
        Some(path)
    } else {
        Some(cwd?.join(path))
    }
}
