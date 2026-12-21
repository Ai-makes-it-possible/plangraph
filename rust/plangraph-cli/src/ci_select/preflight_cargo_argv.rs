//! Classify Cargo before choosing a caller timeout or acquiring a target lease.

use std::{
    io,
    path::{Path, PathBuf},
};

use super::Environment;

pub(super) const ENV_REFUSAL: &str =
    "preflight-process: unsupported or malformed env wrapper prefix";

/// Recognize a tool name independently of its path and executable suffix.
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

pub(super) struct Compiler<'a> {
    pub(super) cargo: &'a [String],
    pub(super) prefix: Vec<EnvChange<'a>>,
}

pub(super) enum EnvChange<'a> {
    Clear,
    Unset(&'a str),
    Set(&'a str, &'a str),
    Chdir(&'a str),
}

impl EnvChange<'_> {
    /// Apply a validated wrapper operation in outer-to-inner order.
    pub(super) fn apply(self, env: &mut Environment, cwd: &mut PathBuf) -> io::Result<()> {
        match self {
            Self::Clear => env.clear(),
            Self::Unset(name) => remove(env, name),
            Self::Set(name, value) => {
                remove(env, name);
                env.insert(name.to_owned(), value.to_owned());
            }
            Self::Chdir(dir) => {
                let dir = cwd.join(dir).canonicalize()?;
                if !dir.is_dir() {
                    return Err(io::ErrorKind::NotADirectory.into());
                }
                *cwd = dir;
            }
        }
        Ok(())
    }
}

/// Use the host's environment name comparison for removal and replacement.
fn remove(env: &mut Environment, name: &str) {
    if cfg!(windows) {
        env.retain(|key, _| !key.eq_ignore_ascii_case(name));
    } else {
        env.remove(name);
    }
}

/// Classify once for both deadline selection and launch, including prefix refusal.
pub(super) fn compiler(command: &[String]) -> Result<Option<Compiler<'_>>, &'static str> {
    let mut cargo = command;
    let mut prefix = Vec::new();
    while let [program, rest @ ..] = cargo {
        if !named(program, "env") {
            break;
        }
        cargo = env_prefix(rest, &mut prefix)?;
    }
    let [program, args @ ..] = cargo else {
        return Ok(None);
    };
    Ok((named(program, "cargo") && compiles(args)).then_some(Compiler { cargo, prefix }))
}

/// Consume one env layer's options, delimiter and assignments before its executable.
fn env_prefix<'a>(
    mut args: &'a [String],
    prefix: &mut Vec<EnvChange<'a>>,
) -> Result<&'a [String], &'static str> {
    let mut chdir = false;
    while let [option, rest @ ..] = args {
        if !option.starts_with('-') {
            break;
        }
        args = rest;
        if option == "--" {
            break;
        }
        let (name, inline) = option
            .split_once('=')
            .map_or((option.as_str(), None), |(name, value)| (name, Some(value)));
        let change = match (name, inline) {
            ("-i" | "--ignore-environment", None) => EnvChange::Clear,
            ("-u", None) | ("--unset", _) => {
                let name = operand(inline, &mut args)?;
                if name.contains('=') {
                    return Err(ENV_REFUSAL);
                }
                EnvChange::Unset(name)
            }
            ("-C", None) | ("--chdir", _) if !chdir => {
                chdir = true;
                EnvChange::Chdir(operand(inline, &mut args)?)
            }
            _ => return Err(ENV_REFUSAL),
        };
        prefix.push(change);
    }
    while let [arg, rest @ ..] = args {
        if arg.is_empty() || arg.starts_with('-') || arg.contains('\0') {
            return Err(ENV_REFUSAL);
        }
        let Some((name, value)) = arg.split_once('=') else {
            break;
        };
        if name.is_empty() {
            return Err(ENV_REFUSAL);
        }
        prefix.push(EnvChange::Set(name, value));
        args = rest;
    }
    Ok(args)
}

/// Read a required operand from the equals form or the next argv token.
fn operand<'a>(inline: Option<&'a str>, args: &mut &'a [String]) -> Result<&'a str, &'static str> {
    let value = match inline {
        Some(value) => value,
        None => {
            let (value, rest) = args.split_first().ok_or(ENV_REFUSAL)?;
            *args = rest;
            value
        }
    };
    if value.is_empty() || value.contains('\0') {
        return Err(ENV_REFUSAL);
    }
    Ok(value)
}

/// Keep only compiler verbs without a Cargo reporting flag before the child delimiter.
fn compiles(args: &[String]) -> bool {
    let mut args = args.iter();
    let mut compiling = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--list" if !compiling => return false,
            "--color" | "--config" | "--manifest-path" | "--lockfile-path" | "-C" | "-Z" => {
                args.next();
            }
            "--" if compiling => return true,
            "--" => {
                if !args.next().is_some_and(|verb| compiling_verb(verb)) {
                    return false;
                }
                compiling = true;
            }
            _ if reporting_flag(arg) => return false,
            _ if !compiling && !arg.starts_with(['-', '+']) => {
                if !compiling_verb(arg) {
                    return false;
                }
                compiling = true;
            }
            _ => (),
        }
    }
    compiling
}

/// Recognize Cargo's help and version flags, including short-option clusters.
fn reporting_flag(arg: &str) -> bool {
    matches!(arg, "--help" | "--version")
        || arg.strip_prefix('-').is_some_and(|short| {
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
