//! Refuse to print a key, token or env file into a session's own output (PreToolUse guard).
//!
//! A fleet session runs with bypassed permissions, so nothing stops `cat ~/.config/plangraph/*`
//! from putting every secret of that directory into the transcript that goes to the model
//! provider. This guard reads the Bash command or the Read tool call, resolves each path
//! (tilde, `$HOME`, relative, `..`, globs against the file system) and refuses a printing verb
//! on a path under the credential list of `src/plangraph/config/secret_paths.json`. Checking a
//! file stays possible: `ls`, `stat`, `test -s` and `wc -c` are not printing verbs.
//!
//! It is a gate for one accident, not a sandbox: it reads the command text and does not model
//! variables other than the home and config-home ones, functions, or a script that opens the
//! file itself.
#[path = "secret_read_paths.rs"]
mod paths;
#[path = "secret_read_search.rs"]
mod search;

use paths::Context;
use pg_hook::{
    shell_argv::{
        directory_builtin, scoped_invocation, shell_scripts, shell_time_modes, ShellTiming,
    },
    shell_words::{base, command_steps, CommandStep},
};
use search::grep_is_quiet;
use serde_json::Value;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

/// Verbs that print the content of their file arguments.
const PRINT_VERBS: &[&str] = &[
    "cat", "tac", "head", "tail", "less", "more", "most", "nl", "od", "xxd", "hexdump", "strings",
    "base64", "sed", "awk", "gawk", "mawk", "bat", "jq", "yq", "cut", "sort", "uniq", "paste",
    "column", "fold", "diff", "cmp", "comm", "zcat", "source", ".", "grep", "egrep", "fgrep", "rg",
    "ag",
];
/// Verbs whose input redirect from a secret file prints nothing.
const QUIET_VERBS: &[&str] = &[
    "wc",
    "test",
    "[",
    "[[",
    "stat",
    "ls",
    "file",
    "sha256sum",
    "sha1sum",
    "md5sum",
    "cksum",
    "true",
    ":",
    "chmod",
    "chown",
];
const MAX_DEPTH: usize = 3;
fn refusal(verb: &str, file: &Path, ctx: &Context) -> String {
    if !file.is_absolute() && ctx.cwd().is_none() {
        return format!(
            "secret-read: refused: {verb} could read {} after an unresolved directory change.",
            file.display()
        );
    }
    let dir = ctx
        .deny
        .iter()
        .find(|denied| file.starts_with(denied))
        .map_or_else(|| file.to_path_buf(), Clone::clone);
    format!(
        "secret-read: refused: {verb} would print {} (under {}), which holds keys, tokens or env \
         files. Check a file with test -s FILE, stat FILE or wc -c FILE; list names with ls; \
         never print the directory.",
        file.display(),
        dir.display()
    )
}

/// The refusal for `command`, or `None` to allow.
pub fn check_command(command: &str, ctx: &Context) -> Option<String> {
    check_depth(command, &mut ctx.clone(), 0, ShellTiming::Bash)
}

/// Inspect a shell command in its current working directory and timing dialect.
fn check_depth(
    command: &str,
    ctx: &mut Context,
    depth: usize,
    shell_time: ShellTiming,
) -> Option<String> {
    let mut directories = Vec::new();
    let mut steps = command_steps(command, shell_time).into_iter().peekable();
    let (mut timed, mut piped) = (0, false);
    while let Some(step) = steps.next() {
        let words = match step {
            CommandStep::Words(words) => words,
            CommandStep::ShellTime(end) => {
                timed = end;
                continue;
            }
            CommandStep::Pipeline => {
                piped = true;
                continue;
            }
            _ => continue,
        };
        let timed = std::mem::take(&mut timed);
        let in_pipeline =
            std::mem::take(&mut piped) || matches!(steps.peek(), Some(CommandStep::Pipeline));
        match words.as_slice() {
            [marker] if marker == "(" => {
                directories.push(ctx.clone());
                continue;
            }
            [marker] if marker == ")" => {
                if let Some(previous) = directories.pop() {
                    *ctx = previous;
                }
                continue;
            }
            _ => {}
        }
        let mut words = words.into_iter();
        let mut operands = Vec::new();
        while let Some(word) = words.next() {
            if word == ">" {
                words.next();
            } else {
                operands.push(word);
            }
        }
        let words = operands;
        let (at, local_command, overrides) = scoped_invocation(&words, timed);
        // `< file` before the verb, as in `< file cat`, or alone as in `$(< file)`.
        for (index, word) in words[..at].iter().enumerate() {
            if word == "<" {
                if let Some(file) = words.get(index + 1).and_then(|t| ctx.secret_in(t)) {
                    return Some(refusal("redirect", &file, ctx));
                }
            }
        }
        let Some(verb) = words.get(at).map(|w| base(w)) else {
            continue;
        };
        let args = &words[at + 1..];
        let command_ctx = (!overrides.is_empty()).then(|| ctx.in_directories(&overrides));
        let command_ctx = command_ctx.as_ref().unwrap_or(ctx);
        if depth < MAX_DEPTH && matches!(verb, "bash" | "sh" | "zsh" | "dash" | "ksh") {
            for script in shell_scripts(args) {
                if let Some(reason) = shell_time_modes(verb).iter().find_map(|&timing| {
                    check_depth(script, &mut command_ctx.clone(), depth + 1, timing)
                }) {
                    return Some(reason);
                }
            }
        }
        let grep_family = verb.ends_with("grep") || matches!(verb, "rg" | "ag");
        let prints = if grep_family {
            !grep_is_quiet(verb, args)
        } else {
            PRINT_VERBS.contains(&verb)
        };
        let find_exec = verb == "find"
            && args
                .iter()
                .any(|a| matches!(a.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir"));
        for (index, word) in args.iter().enumerate() {
            let redirect = word == "<";
            let target = if redirect {
                args.get(index + 1)
            } else {
                Some(word)
            };
            let Some(target) = target else { continue };
            let reads = if redirect {
                !QUIET_VERBS.contains(&verb)
            } else {
                prints || find_exec
            };
            if reads {
                let reader_ctx = if redirect { &*ctx } else { command_ctx };
                if let Some(file) = reader_ctx.secret_in(target) {
                    return Some(refusal(verb, &file, reader_ctx));
                }
            }
        }
        if depth < MAX_DEPTH && verb == "eval" {
            let script = args.strip_prefix(&["--".into()]).unwrap_or(args).join(" ");
            let reason = if local_command && !in_pipeline {
                check_depth(&script, ctx, depth + 1, shell_time)
            } else {
                check_depth(&script, &mut command_ctx.clone(), depth + 1, shell_time)
            };
            if reason.is_some() {
                return reason;
            }
        }
        if local_command && !in_pipeline {
            if let Some(action) = directory_builtin(verb, args) {
                ctx.change_directory(action);
            }
        }
    }
    None
}

/// The refusal for one tool call, or `None` to allow. `Grep` defaults to the hook's directory;
/// `Glob` lists names and stays allowed.
pub fn check_tool(tool: &str, input: &Value, ctx: &Context) -> Option<String> {
    let path = match tool {
        "Bash" | "exec_command" => {
            let command = input["command"]
                .as_str()
                .or_else(|| input["cmd"].as_str())?;
            return check_command(command, ctx);
        }
        "Read" => input["file_path"].as_str()?,
        "Grep" => {
            return ctx
                .secret_in_search(input["path"].as_str().unwrap_or("."))
                .map(|file| refusal(tool, &file, ctx))
        }
        _ => return None,
    };
    ctx.secret_in(path).map(|file| refusal(tool, &file, ctx))
}

/// Entry of the `pg-hook secret-read` subcommand: PreToolUse payload on `input`, refusal text on
/// `diagnostic`, exit code 2 on a refusal and 0 otherwise (an unreadable payload is not a call).
pub fn hook(input: impl BufRead, diagnostic: &mut impl Write) -> i32 {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    match home {
        Some(home) => run_with(input, diagnostic, &home, xdg.as_deref()),
        None => 0,
    }
}

fn run_with(
    input: impl BufRead,
    diagnostic: &mut impl Write,
    home: &Path,
    xdg: Option<&Path>,
) -> i32 {
    let Ok(payload) = serde_json::from_reader::<_, Value>(input) else {
        return 0;
    };
    if payload["hook_event_name"] != "PreToolUse" {
        return 0;
    }
    let cwd = payload["cwd"]
        .as_str()
        .map_or_else(|| home.to_path_buf(), PathBuf::from);
    let ctx = Context::new(home, xdg, &cwd);
    let Some(tool) = payload["tool_name"].as_str() else {
        return 0;
    };
    match check_tool(tool, &payload["tool_input"], &ctx) {
        Some(reason) => {
            let _ = writeln!(diagnostic, "{reason}");
            2
        }
        None => 0,
    }
}

#[cfg(test)]
use serde_json::json;
#[cfg(test)]
#[path = "secret_read_tests.rs"]
mod tests;
