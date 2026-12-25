//! Refuse a push that switches off the pre-push hook on a protected branch (rule 3.55).

mod target;

use crate::{
    shell_argv::{shell_scripts, shell_time_modes, ShellTiming},
    shell_walk::{self, relative_directory, Call},
    shell_words::base,
};
use std::path::{Path, PathBuf};

/// Shells, `eval` and aliases are followed this many levels.
const DEPTH: u8 = 3;

/// Programs that start another program named later in their arguments.
const LAUNCHERS: &[&str] = &[
    "flock",
    "watch",
    "parallel",
    "systemd-run",
    "strace",
    "chrt",
];

const REFUSAL: &str = "bash-guard: DENIED (rule 3.55) - this push skips the pre-push hook and may update a land/, batch/, lane/ or train/ branch. Run the push with its hook, or ask routing for a rule 3.55 grant.";

/// The refusal for one Bash hook payload, `None` to let it through.
pub fn refusal(payload: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(payload).ok()?;
    if value["tool_name"] != "Bash" {
        return None;
    }
    let command = value["tool_input"]["command"].as_str()?;
    let lower = command.to_ascii_lowercase();
    let mut scan = Scan {
        mentions: lower.contains("no-veri")
            || lower.contains("hookspath")
            || command.contains("GIT_CONFIG"),
        overridden: false,
    };
    let cwd = value["cwd"].as_str().map(Path::new);
    scan.script(command, cwd, 0, ShellTiming::Bash)
}

/// What the whole input and its earlier commands established for later ones.
struct Scan {
    /// The text names an override, so a word the shell expands may carry it.
    mentions: bool,
    /// An earlier command changed the hook setting or where Git reads it.
    overridden: bool,
}

/// How one Git invocation was started.
#[derive(Clone)]
struct Git {
    cwd: Option<PathBuf>,
    /// `-c` settings in order.
    inline: Vec<(String, String)>,
    /// The command line or its environment replaces the hook setting.
    overridden: bool,
    /// Another program or a substitution supplies operands.
    fed: bool,
}

/// Whether setting this variable changes which configuration Git reads.
fn replaces_config(name: &str) -> bool {
    name.starts_with("GIT_CONFIG") || matches!(name, "HOME" | "XDG_CONFIG_HOME")
}

/// Whether a word is assigned by the shell and therefore unknown here.
fn expands(word: &str) -> bool {
    word.contains(['$', '`'])
}

impl Scan {
    /// Inspect every command of one script.
    fn script(
        &mut self,
        text: &str,
        cwd: Option<&Path>,
        depth: u8,
        timing: ShellTiming,
    ) -> Option<String> {
        shell_walk::find(text, cwd, timing, &mut |call| {
            self.command(call, depth, timing)
        })
    }

    /// Follow one command to the Git invocation it may make.
    fn command(&mut self, call: &Call<'_>, depth: u8, timing: ShellTiming) -> Option<String> {
        let assigned = call.prefix.iter().any(|word| {
            word.split_once('=')
                .is_some_and(|(name, _)| replaces_config(name))
        });
        let verb = base(call.verb).trim_end_matches(".exe");
        let git = Git {
            cwd: call.cwd.map(Path::to_owned),
            inline: Vec::new(),
            overridden: assigned,
            fed: call.split || call.prefix.iter().any(|word| base(word) == "xargs"),
        };
        match verb {
            "" => self.overridden |= assigned,
            "export" | "declare" | "typeset" | "unset" => {
                self.overridden |= call
                    .args
                    .iter()
                    .any(|arg| replaces_config(arg.split('=').next().unwrap_or(arg)));
            }
            "git" => return self.git(call.args, git, depth),
            "eval" => return self.nested(&[&call.args.join(" ")], call.cwd, depth, &[timing]),
            "bash" | "sh" | "zsh" | "dash" | "ksh" => {
                let scripts = shell_scripts(call.args);
                return self.nested(&scripts, call.cwd, depth, shell_time_modes(verb));
            }
            _ if LAUNCHERS.contains(&verb) => {
                if let Some(at) = call.args.iter().position(|arg| base(arg) == "git") {
                    let fed = git.fed || verb == "parallel";
                    return self.git(&call.args[at + 1..], Git { fed, ..git }, depth);
                }
                let scripts: Vec<&str> = call
                    .args
                    .iter()
                    .filter(|arg| arg.contains(' '))
                    .map(String::as_str)
                    .collect();
                return self.nested(&scripts, call.cwd, depth, &[timing]);
            }
            _ if expands(call.verb) && call.args.iter().any(|arg| arg == "push") => {
                return self.git(call.args, git, depth);
            }
            _ => {}
        }
        None
    }

    /// Inspect scripts one level down, refusing an override nested too deep to read.
    fn nested(
        &mut self,
        scripts: &[impl AsRef<str>],
        cwd: Option<&Path>,
        depth: u8,
        timings: &[ShellTiming],
    ) -> Option<String> {
        if depth >= DEPTH {
            return (self.mentions && !scripts.is_empty()).then(|| REFUSAL.to_owned());
        }
        scripts.iter().find_map(|script| {
            timings
                .iter()
                .find_map(|&timing| self.script(script.as_ref(), cwd, depth + 1, timing))
        })
    }

    /// Read Git's global options, then its push, configuration write or alias.
    fn git(&mut self, args: &[String], mut git: Git, depth: u8) -> Option<String> {
        let mut at = 0;
        while let Some(word) = args.get(at).filter(|word| word.starts_with('-')) {
            let next = args.get(at + 1).map(String::as_str).unwrap_or_default();
            let mut taken = 2;
            match word.as_str() {
                "-C" => {
                    git.cwd = (!expands(next))
                        .then(|| relative_directory(git.cwd.as_deref(), next))
                        .flatten();
                }
                "-c" => {
                    let (key, value) = next.split_once('=').unwrap_or((next, "true"));
                    git.overridden |= key.eq_ignore_ascii_case("core.hooksPath");
                    git.inline
                        .push((key.to_ascii_lowercase(), value.to_owned()));
                }
                "--config-env" => git.overridden |= names_hook_setting(next),
                "--git-dir" | "--work-tree" => git.cwd = None,
                "--namespace" => {}
                other => {
                    taken = 1;
                    if let Some(value) = other.strip_prefix("--config-env=") {
                        git.overridden |= names_hook_setting(value);
                    } else if other.starts_with("--git-dir=") || other.starts_with("--work-tree=") {
                        git.cwd = None;
                    }
                }
            }
            at += taken;
        }
        let (verb, rest) = args.get(at..)?.split_first()?;
        match verb.as_str() {
            "push" => self.push(rest, &git),
            "config" => {
                self.overridden |= writes_hook_setting(rest);
                None
            }
            alias => self.alias(alias, rest, git, depth),
        }
    }

    /// Expand a configured or command-line alias.
    fn alias(&mut self, name: &str, rest: &[String], git: Git, depth: u8) -> Option<String> {
        let value = target::setting(&git, &format!("alias.{name}"))?;
        let rest = rest.iter().map(String::as_str);
        if let Some(script) = value.strip_prefix('!') {
            let tail = shlex::try_join(rest).ok()?;
            let script = format!("{script} {tail}");
            let before = self.overridden;
            self.overridden |= git.overridden;
            let found = self.nested(&[script], git.cwd.as_deref(), depth, &[ShellTiming::Bash]);
            self.overridden = before;
            return found;
        }
        if depth >= DEPTH {
            return self.mentions.then(|| REFUSAL.to_owned());
        }
        let words: Vec<String> = shlex::split(&value)?
            .into_iter()
            .chain(rest.map(str::to_owned))
            .collect();
        self.git(&words, git, depth + 1)
    }

    /// Refuse a push that skips its hook unless every destination is shown to be unprotected.
    fn push(&self, args: &[String], git: &Git) -> Option<String> {
        let push = target::Push::read(args);
        let hidden = self.mentions && args.iter().any(|arg| expands(arg));
        let skipped = push.no_verify
            || push.dry_short
            || git.overridden
            || self.overridden
            || hidden
            || target::hooks_disabled(git);
        if !skipped || (!hidden && target::unprotected(&push, git)) {
            return None;
        }
        Some(match push.dry_short {
            true => format!("{REFUSAL} For a dry run, write --dry-run."),
            false => REFUSAL.to_owned(),
        })
    }
}

/// Whether a `--config-env` operand replaces the hook setting.
fn names_hook_setting(value: &str) -> bool {
    value
        .split('=')
        .next()
        .is_some_and(|key| key.eq_ignore_ascii_case("core.hooksPath"))
}

/// Whether a `git config` call changes or removes the hook setting.
fn writes_hook_setting(args: &[String]) -> bool {
    let has = |names: &[&str]| args.iter().any(|arg| names.contains(&arg.as_str()));
    if has(&[
        "--remove-section",
        "--rename-section",
        "remove-section",
        "rename-section",
    ]) {
        return args.iter().any(|arg| arg.eq_ignore_ascii_case("core"));
    }
    let Some(at) = args
        .iter()
        .position(|arg| arg.eq_ignore_ascii_case("core.hooksPath"))
    else {
        return false;
    };
    has(&["--unset", "--unset-all", "unset"])
        || (at + 1 < args.len() && !has(&["--get", "--get-all", "get"]))
}
