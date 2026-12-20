//! Classify Cargo before choosing a caller timeout or acquiring a target lease.

use std::path::Path;

fn named(arg: &str, tool: &str) -> bool {
    Path::new(arg).file_name().is_some_and(|name| {
        name.eq_ignore_ascii_case(tool)
            || Path::new(name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                && Path::new(name)
                    .file_stem()
                    .is_some_and(|stem| stem.eq_ignore_ascii_case(tool))
    })
}

/// The real Cargo argv and any environment prefix that must be applied before placement.
pub(super) fn compiler(command: &[String]) -> Option<(&[String], &[String])> {
    let mut cargo = command;
    let mut prefix = &command[..0];
    if command.first().is_some_and(|arg| named(arg, "env")) {
        let mut args = command.iter().enumerate().skip(1);
        while let Some((index, arg)) = args.next() {
            match arg.as_str() {
                "-u" | "--unset" | "-C" | "--chdir" => {
                    args.next();
                }
                "--" => {
                    cargo = command.get(index + 1..)?;
                    prefix = &command[1..index];
                    break;
                }
                _ if arg.starts_with('-') || arg.contains('=') => (),
                _ => {
                    cargo = &command[index..];
                    prefix = &command[1..index];
                    break;
                }
            }
        }
    }
    let [program, args @ ..] = cargo else {
        return None;
    };
    (named(program, "cargo") && compiles(args)).then_some((cargo, prefix))
}

fn compiles(args: &[String]) -> bool {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--list" | "--version" | "--help" => return false,
            "--color" | "--config" | "--manifest-path" | "--lockfile-path" | "-C" | "-Z" => {
                args.next();
            }
            "--" => return args.next().is_some_and(|arg| compiling_verb(arg)),
            _ if reporting_flag(arg) => return false,
            _ if arg.starts_with(['-', '+']) => (),
            _ => {
                return compiling_verb(arg)
                    && !args
                        .take_while(|arg| arg.as_str() != "--")
                        .any(|arg| arg == "--help" || arg == "-h");
            }
        }
    }
    false
}

fn reporting_flag(arg: &str) -> bool {
    arg.strip_prefix('-').is_some_and(|short| {
        short
            .chars()
            .all(|flag| matches!(flag, 'v' | 'q' | 'V' | 'h'))
            && short.contains(['V', 'h'])
    })
}

/// Match Cargo's inspection commands. Unknown aliases can invoke a build.
fn compiling_verb(verb: &str) -> bool {
    !matches!(
        verb,
        "fmt"
            | "metadata"
            | "version"
            | "help"
            | "locate-project"
            | "pkgid"
            | "search"
            | "info"
            | "tree"
            | "read-manifest"
            | "verify-project"
            | "fetch"
            | "generate-lockfile"
            | "update"
            | "add"
            | "remove"
            | "login"
            | "logout"
    )
}
