use super::{parse_shell, wrappers};

/// Refuse full command-line process polling in a wait loop.
pub fn process_wait_refusal(command: &str) -> Option<&'static str> {
    full_process_wait(command, 0, false).then_some(
        "bash-guard: DENIED - pgrep -f can match other sessions or the wait itself. Use a file marker with `plangraph wait files --result done.json --deadline 3600`.",
    )
}

/// Follow the shared shell parser's loop, wrapper and expansion boundaries.
fn full_process_wait(command: &str, depth: usize, inside_loop: bool) -> bool {
    if depth > 3 {
        return false;
    }
    let Some(shell) = parse_shell(command, true) else {
        return false;
    };
    shell
        .expansions
        .iter()
        .any(|(body, looped)| full_process_wait(body, depth + 1, inside_loop || *looped))
        || shell.commands.iter().enumerate().any(|(index, command)| {
            let inside_loop = inside_loop || shell.inside_loop[index] || shell.inside_for[index];
            let command = wrappers::command_words(command);
            (inside_loop && command[0] == "pgrep" && full_flag(&command[1..]))
                || wrappers::script(&command)
                    .is_some_and(|body| full_process_wait(body, depth + 1, inside_loop))
        })
}

/// Recognize procps long-option abbreviations and clustered short flags.
fn full_flag(args: &[String]) -> bool {
    args.iter().take_while(|arg| *arg != "--").any(|arg| {
        arg.strip_prefix("--")
            .is_some_and(|option| !option.is_empty() && "full".starts_with(option))
            || arg.strip_prefix('-').is_some_and(|flags| {
                flags.bytes().all(|flag| flag.is_ascii_alphabetic()) && flags.contains('f')
            })
    })
}
