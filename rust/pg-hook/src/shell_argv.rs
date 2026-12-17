//! Shared parsing of verbs and shell-command arguments in hook input.
use crate::shell_words::{base, is_assignment};
const WRAPPERS: &[&str] = &[
    "sudo", "env", "command", "builtin", "exec", "time", "nice", "nohup", "timeout", "xargs",
    "stdbuf", "setsid", "ionice",
];
/// Short options of a wrapper that take the next word as their value (`sudo -u root`).
fn wrapper_short_value(wrapper: &str, flag: char) -> bool {
    match wrapper {
        "sudo" => "ughpCDRTUrt".contains(flag),
        "env" => "uCS".contains(flag),
        "xargs" => "IJnPLsEdal".contains(flag),
        "timeout" => "sk".contains(flag),
        "nice" => flag == 'n',
        "ionice" => "cnp".contains(flag),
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
            "--user" | "--group" | "--host" | "--prompt" | "--chdir" | "--role" | "--type"
        ) | ("env", "--unset" | "--chdir" | "--split-string")
            | (
                "xargs",
                "--max-args"
                    | "--max-procs"
                    | "--max-lines"
                    | "--delimiter"
                    | "--arg-file"
                    | "--max-chars"
                    | "--eof"
            )
            | ("timeout", "--signal" | "--kill-after")
            | ("nice", "--adjustment")
            | ("time", "--format" | "--output")
    )
}

/// The index of the word after a wrapper's options, their values, assignments and, for
/// `timeout`, its duration.
fn skip_wrapper_options(words: &[String], mut at: usize, wrapper: &str) -> usize {
    while let Some(word) = words.get(at) {
        if let Some(long) = word.strip_prefix("--").filter(|l| !l.is_empty()) {
            at += 1;
            let name = format!("--{}", long.split('=').next().unwrap_or_default());
            if !long.contains('=') && wrapper_long_value(wrapper, &name) {
                at += 1;
            }
        } else if word.len() > 1 && word.starts_with('-') {
            at += 1;
            // The cluster's last flag takes the next word unless its value is attached.
            let mut cluster = word[1..].chars();
            while let Some(flag) = cluster.next() {
                if wrapper_short_value(wrapper, flag) {
                    if cluster.as_str().is_empty() {
                        at += 1;
                    }
                    break;
                }
            }
        } else if is_assignment(word)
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
    at
}

/// Words that start a command without being it.
pub(crate) const RESERVED: &[&str] = &["if", "then", "do", "elif", "else", "while", "until", "!"];

/// The index of the verb: past assignments, redirections with their targets, reserved words and
/// wrappers with their options. A bare digits word is the descriptor of `2>&1`, whose operator
/// the splitter drops.
pub fn verb_index(words: &[String]) -> (usize, bool) {
    let mut at = 0;
    let mut local_command = true;
    while let Some(word) = words.get(at) {
        if is_assignment(word)
            || RESERVED.contains(&word.as_str())
            || word.chars().all(|c| c.is_ascii_digit())
        {
            at += 1;
        } else if word == ">" || word == "<" {
            at += 2;
        } else if let Some(wrapper) = Some(base(word)).filter(|w| WRAPPERS.contains(w)) {
            local_command &= matches!(wrapper, "command" | "builtin");
            at = skip_wrapper_options(words, at + 1, wrapper);
        } else {
            break;
        }
    }
    (at.min(words.len()), local_command)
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
            at += if matches!(arg.as_str(), "--rcfile" | "--init-file") {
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
