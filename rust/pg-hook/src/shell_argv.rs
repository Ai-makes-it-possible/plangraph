//! Shared parsing of verbs and shell-command arguments in hook input.
use crate::shell_words::{base, is_assignment};
use std::path::{Component, Path, PathBuf};
const WRAPPERS: &[&str] = &[
    "sudo", "env", "command", "builtin", "exec", "time", "nice", "nohup", "timeout", "xargs",
    "stdbuf", "setsid", "ionice",
];
/// Short options of a wrapper that take the next word as their value (`sudo -u root`).
fn wrapper_short_value(wrapper: &str, flag: char) -> bool {
    match wrapper {
        "sudo" => "ughpCDRTUrt".contains(flag),
        "env" => "uCS".contains(flag),
        "xargs" => "IJnPLsEda".contains(flag),
        "timeout" => "sk".contains(flag),
        "nice" => flag == 'n',
        "ionice" => "cnpPu".contains(flag),
        "stdbuf" => "ioe".contains(flag),
        "time" => "fo".contains(flag),
        "exec" => flag == 'a',
        _ => false,
    }
}

/// Long options of a wrapper that take the next word as their value when written without `=`.
fn wrapper_long_value(wrapper: &str, name: &str) -> bool {
    matches!(
        (wrapper, name),
        (
            "sudo",
            "--user"
                | "--group"
                | "--host"
                | "--prompt"
                | "--chdir"
                | "--role"
                | "--type"
                | "--command-timeout"
                | "--close-from"
                | "--chroot"
                | "--other-user"
        ) | ("env", "--unset" | "--chdir" | "--split-string")
            | (
                "xargs",
                "--max-args"
                    | "--max-procs"
                    | "--max-lines"
                    | "--delimiter"
                    | "--arg-file"
                    | "--max-chars"
                    | "--process-slot-var"
            )
            | ("timeout", "--signal" | "--kill-after")
            | ("nice", "--adjustment")
            | ("time", "--format" | "--output")
            | ("stdbuf", "--input" | "--output" | "--error")
            | (
                "ionice",
                "--class" | "--classdata" | "--pid" | "--pgid" | "--uid"
            )
    )
}

/// The index of the word after a wrapper's options, their values, assignments and, for
/// `timeout`, its duration.
fn skip_wrapper_options<'a>(
    words: &'a [String],
    mut at: usize,
    wrapper: &str,
) -> (usize, Option<&'a str>) {
    let mut directory = None;
    while let Some(word) = words.get(at) {
        if word == "--" {
            at += 1;
            break;
        }
        if word.starts_with("--") {
            at += 1;
            let (name, attached) = word
                .split_once('=')
                .map_or((word.as_str(), None), |(name, value)| (name, Some(value)));
            if wrapper_long_value(wrapper, name) {
                let value = attached.or_else(|| {
                    at += 1;
                    words.get(at - 1).map(String::as_str)
                });
                if name == "--chdir" {
                    directory = value;
                }
            }
        } else if word.len() > 1 && word.starts_with('-') {
            at += 1;
            // The cluster's last flag takes the next word unless its value is attached.
            let mut cluster = word[1..].chars();
            while let Some(flag) = cluster.next() {
                if wrapper_short_value(wrapper, flag) {
                    let value = if cluster.as_str().is_empty() {
                        at += 1;
                        words.get(at - 1).map(String::as_str)
                    } else {
                        Some(cluster.as_str())
                    };
                    if matches!((wrapper, flag), ("env", 'C') | ("sudo", 'D')) {
                        directory = value;
                    }
                    break;
                }
                if wrapper == "xargs" && matches!(flag, 'e' | 'i' | 'l') {
                    break;
                }
            }
        } else if is_assignment(word)
            || (wrapper == "env" && word == "-")
            || (wrapper != "timeout" && word.chars().all(|c| c.is_ascii_digit()))
        {
            at += 1;
        } else {
            break;
        }
    }
    if wrapper == "timeout" && words.get(at).is_some() {
        at += 1;
    }
    (at, directory)
}

/// Words that start a command without being it.
pub(crate) const RESERVED: &[&str] = &["if", "then", "do", "elif", "else", "while", "until", "!"];

/// How a shell recognizes the timing keyword and any modifiers that follow it.
#[derive(Clone, Copy)]
pub enum ShellTiming {
    External,
    Keyword,
    Bash,
}

/// Recognize unquoted timing keywords and their modifiers at a pipeline prefix.
#[derive(Default)]
pub(super) enum TimingPrefix {
    #[default]
    Before,
    Options,
    AfterPortable,
    AfterOptions,
    Closed,
}

impl TimingPrefix {
    /// Return whether this word belongs to a lexical timing prefix.
    pub(super) fn word(&mut self, word: &str, plain: bool, timing: ShellTiming) -> bool {
        use TimingPrefix::*;
        if !plain || matches!(self, Closed) || matches!(timing, ShellTiming::External) {
            *self = Closed;
            return false;
        }
        match word {
            "time" => *self = Options,
            "-p" if matches!(timing, ShellTiming::Bash) && matches!(self, Options) => {
                *self = AfterPortable
            }
            "--" if matches!(timing, ShellTiming::Bash)
                && matches!(self, Options | AfterPortable) =>
            {
                *self = AfterOptions
            }
            word if RESERVED.contains(&word) => {
                *self = Before;
                return false;
            }
            _ => {
                *self = Closed;
                return false;
            }
        }
        true
    }
}

/// The index of the verb: past assignments, redirections with their targets, reserved words and
/// wrappers with their options. A bare digits word is the descriptor of `2>&1`, whose operator
/// the splitter drops.
pub fn verb_index(words: &[String]) -> (usize, bool) {
    let (at, local, _) = invocation(words);
    (at, local)
}

/// Find the verb, whether it runs in the current shell, and command-local directory overrides.
pub fn invocation(words: &[String]) -> (usize, bool, Vec<&str>) {
    scoped_invocation(words, 0)
}

/// A lexical timing keyword is part of the current shell's pipeline.
pub fn scoped_invocation(words: &[String], timing_end: usize) -> (usize, bool, Vec<&str>) {
    let mut at = 0;
    let mut local_command = true;
    let mut directories = Vec::new();
    while let Some(word) = words.get(at) {
        if at < timing_end
            || is_assignment(word)
            || RESERVED.contains(&word.as_str())
            || word.chars().all(|c| c.is_ascii_digit())
        {
            at += 1;
        } else if word == ">" || word == "<" {
            at += 2;
        } else if let Some(wrapper) = Some(base(word)).filter(|w| WRAPPERS.contains(w)) {
            if wrapper == "command"
                && words[at + 1..]
                    .iter()
                    .take_while(|arg| arg.starts_with('-') && arg.as_str() != "--")
                    .any(|arg| !arg[1..].bytes().all(|flag| flag == b'p'))
            {
                break;
            }
            if wrapper == "builtin"
                && words
                    .get(at + 1)
                    .is_some_and(|arg| arg.starts_with('-') && arg != "--")
            {
                break;
            }
            local_command &= matches!(wrapper, "command" | "builtin");
            let (next, directory) = skip_wrapper_options(words, at + 1, wrapper);
            at = next;
            directories.extend(directory);
        } else {
            break;
        }
    }
    (at.min(words.len()), local_command, directories)
}

/// Check both timing interpretations when the generic sh command can select either dialect.
pub fn shell_time_modes(verb: &str) -> &'static [ShellTiming] {
    use ShellTiming::*;
    match verb {
        "bash" | "ksh" => &[Bash],
        "zsh" => &[Keyword],
        "sh" => &[External, Bash],
        _ => &[External],
    }
}

/// Directory builtins that can affect following commands in the same shell.
pub enum DirectoryBuiltin<'a> {
    Cd(&'a str, bool),
    Push(&'a str),
    StackPush(&'a str),
    Pop,
    Swap,
    Rotate { index: usize, from_end: bool },
    Remove { index: usize, from_end: bool },
    StackOnly,
    Unknown,
}

/// Read literal directory and stack operations, keeping unsupported operands indeterminate.
pub fn directory_builtin<'a>(verb: &str, args: &'a [String]) -> Option<DirectoryBuiltin<'a>> {
    use DirectoryBuiltin::*;
    match verb {
        "cd" | "chdir" => {
            Some(cd_arguments(args).map_or(Unknown, |(path, physical)| Cd(path, physical)))
        }
        "pushd" | "popd" => {
            let operands: Vec<_> = args.iter().map(String::as_str).collect();
            let (no_cd, operands) = match operands.as_slice() {
                ["-n", rest @ ..] => (true, rest),
                rest => (false, rest),
            };
            let (terminated, operands) = match operands {
                ["--", rest @ ..] => (true, rest),
                rest => (false, rest),
            };
            Some(match (verb, operands, no_cd) {
                ("pushd", [path], true) if terminated || !path.starts_with(['+', '-']) => {
                    StackPush(path)
                }
                (_, _, true) => StackOnly,
                ("pushd", [], false) => Swap,
                ("popd", _, false) if terminated => Pop,
                ("popd", [] | ["+0"], false) => Pop,
                ("pushd", [path], false) if terminated || !path.starts_with(['+', '-']) => {
                    Push(path)
                }
                ("pushd" | "popd", [position], false) => {
                    stack_index(position).map_or(Unknown, |(index, from_end)| {
                        if verb == "pushd" {
                            Rotate { index, from_end }
                        } else {
                            Remove { index, from_end }
                        }
                    })
                }
                _ => Unknown,
            })
        }
        _ => None,
    }
}

/// Parse a stack index counted from either end of the directory stack.
fn stack_index(position: &str) -> Option<(usize, bool)> {
    let (sign, digits) = position.split_at_checked(1)?;
    if !matches!(sign, "+" | "-") || !digits.bytes().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    Some((digits.parse().ok()?, sign == "-"))
}

/// Read cd's literal destination and whether the last directory mode is physical.
pub fn cd_arguments(args: &[String]) -> Option<(&str, bool)> {
    let mut args = args.iter().peekable();
    let mut physical = false;
    while let Some(option) = args.next_if(|arg| {
        arg.strip_prefix('-').is_some_and(|flags| {
            !flags.is_empty() && flags.bytes().all(|flag| matches!(flag, b'L' | b'P' | b'e'))
        })
    }) {
        if let Some(mode) = option.bytes().rfind(|flag| matches!(flag, b'L' | b'P')) {
            physical = mode == b'P';
        }
    }
    let word = match args.next().map(String::as_str) {
        Some("--") => args.next().map_or("~", String::as_str),
        Some(word) if word == "-" || !word.starts_with('-') => word,
        None => "~",
        _ => return None,
    };
    args.next().is_none().then_some((word, physical))
}

/// Normalize a logical directory path without following symlinks.
pub fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Candidate scripts of a shell's arguments, read as a shell reads them: a `c` anywhere in a
/// short-option cluster marks command mode. Options can consume the rest of the cluster or the
/// next word. Check both command spellings because the supported shells parse clusters differently.
pub fn shell_scripts(args: &[String]) -> Vec<&str> {
    let (mut out, mut command_mode, mut at) = (Vec::new(), false, 0);
    while let Some(arg) = args.get(at) {
        if arg == "-" || arg == "--" {
            at += 1;
            break;
        }
        if arg.starts_with("--") {
            at += if matches!(arg.as_str(), "--rcfile" | "--init-file" | "--emulate") {
                2
            } else {
                1
            };
        } else if arg.starts_with(['-', '+']) {
            let mut next = at + 1;
            for (index, flag) in arg.char_indices().skip(1) {
                let rest = &arg[index + flag.len_utf8()..];
                if flag == 'c' {
                    command_mode = true;
                    out.extend(args.get(next).map(String::as_str));
                    if !rest.is_empty() {
                        out.push(rest);
                    }
                } else if matches!(flag, 'o' | 'O') {
                    next += usize::from(rest.is_empty());
                    break;
                }
            }
            at = next;
        } else {
            break;
        }
    }
    if command_mode {
        out.extend(args.get(at).map(String::as_str));
    }
    out
}
