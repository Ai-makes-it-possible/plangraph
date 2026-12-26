//! Require a scoped rule 3.55 grant for pushes that skip the pre-push hook.

mod eligible;
mod target;

use crate::{
    push_grant::{self, Scope},
    shell_argv::{shell_scripts, shell_time_modes, ShellTiming},
    shell_walk::{self, relative_directory, Call},
    shell_words::base,
};
use std::path::{Path, PathBuf};
use target::Push;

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

const REFUSAL: &str = "bash-guard: DENIED (rule 3.55) - this push skips the pre-push hook or its repository cannot be read. Run the push with its hook, or ask routing for a rule 3.55 grant.";
const DRY_RUN: &str = "bash-guard: DENIED (rule 3.55) - dry-run screening: this dry run may name a land/, batch/, lane/, train/ or codex/batch- branch. Ask routing for a rule 3.55 grant.";

/// The refusal for one Bash hook payload, `None` to let it through.
pub fn refusal(payload: &[u8]) -> Option<String> {
    refusal_with(payload, &push_grant::lookup)
}

type Lookup<'a> = dyn Fn(&str, Scope<'_>) -> Option<String> + 'a;

/// Apply the Bash policy with a routing lookup for the trusted session.
fn refusal_with(payload: &[u8], lookup: &Lookup<'_>) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(payload).ok()?;
    if value["tool_name"] != "Bash" {
        return None;
    }
    let command = value["tool_input"]["command"].as_str()?;
    let owner = value["session_id"].as_str();
    // Earlier commands and dynamic shell words can change Git configuration or refspecs.
    let grant = owner.filter(|owner| !owner.is_empty() && literal_git(command));
    let lower = command.to_ascii_lowercase();
    let mut scan = Scan {
        mentions: lower.contains("no-veri")
            || lower.contains("hookspath")
            || command.contains("GIT_CONFIG"),
        overridden: false,
        moved: false,
        around: Git::default(),
        owner: grant,
        lookup,
    };
    let cwd = value["cwd"].as_str().map(Path::new);
    scan.script(command, cwd, 0, ShellTiming::Bash)
}

/// A grant can cover one literal Git command whose effective operands can be inspected.
fn literal_git(command: &str) -> bool {
    let command = command.trim();
    command.split_ascii_whitespace().next() == Some("git")
        && command
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" \t-_./:=+@%'\"".contains(&b))
}

/// What the whole input and its earlier commands established for later ones.
struct Scan<'a> {
    /// The text names an override, so a word the shell expands may carry it.
    mentions: bool,
    /// An earlier command changed the hook setting or where Git reads it.
    overridden: bool,
    /// An earlier command pointed Git at another repository.
    moved: bool,
    /// What the command that started the current script established for it.
    around: Git,
    owner: Option<&'a str>,
    lookup: &'a Lookup<'a>,
}

/// How one Git invocation was started.
#[derive(Clone, Default)]
struct Git {
    cwd: Option<PathBuf>,
    /// `-c` settings in order.
    inline: Vec<(String, String)>,
    /// The command line or its environment replaces the hook setting.
    overridden: bool,
    /// An option or the environment names the repository, so `cwd` does not.
    moved: bool,
    /// Another program or a substitution supplies operands.
    fed: bool,
}

/// Whether setting this variable changes which configuration Git reads.
fn replaces_config(name: &str) -> bool {
    name.starts_with("GIT_CONFIG") || matches!(name, "HOME" | "XDG_CONFIG_HOME")
}

/// Whether setting this variable changes which repository Git works on.
fn moves_repository(name: &str) -> bool {
    matches!(name, "GIT_DIR" | "GIT_WORK_TREE" | "GIT_COMMON_DIR")
}

/// Whether a word is assigned by the shell and therefore unknown here.
fn expands(word: &str) -> bool {
    word.contains(['$', '`'])
}

impl Scan<'_> {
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
        let prefixed = |test: fn(&str) -> bool| {
            call.prefix
                .iter()
                .any(|word| word.split_once('=').is_some_and(|(name, _)| test(name)))
        };
        let (assigned, moved) = (prefixed(replaces_config), prefixed(moves_repository));
        let verb = base(call.verb).trim_end_matches(".exe");
        let git = Git {
            cwd: call.cwd.map(Path::to_owned),
            inline: Vec::new(),
            overridden: assigned || self.around.overridden,
            moved: moved || self.moved || self.around.moved,
            fed: call.split
                || self.around.fed
                || call.prefix.iter().any(|word| base(word) == "xargs"),
        };
        match verb {
            "" => {
                self.overridden |= assigned;
                self.moved |= moved;
            }
            "export" | "declare" | "typeset" | "unset" => {
                let named = |test: fn(&str) -> bool| {
                    call.args
                        .iter()
                        .any(|arg| test(arg.split('=').next().unwrap_or(arg)))
                };
                self.overridden |= named(replaces_config);
                self.moved |= named(moves_repository);
            }
            "git" => return self.git(call.args, git, depth),
            "eval" => {
                let words = call.args.strip_prefix(&["--".into()]).unwrap_or(call.args);
                return self.within(&git, &[words.join(" ")], call.cwd, depth, &[timing]);
            }
            "bash" | "sh" | "zsh" | "dash" | "ksh" => {
                let scripts = shell_scripts(call.args);
                return self.within(&git, &scripts, call.cwd, depth, shell_time_modes(verb));
            }
            _ if LAUNCHERS.contains(&verb) => {
                let fed = git.fed || verb == "parallel";
                let git = Git { fed, ..git };
                if let Some(at) = call.args.iter().position(|arg| base(arg) == "git") {
                    return self.git(&call.args[at + 1..], git, depth);
                }
                let scripts: Vec<&str> = call
                    .args
                    .iter()
                    .filter(|arg| arg.contains(' '))
                    .map(String::as_str)
                    .collect();
                return self.within(&git, &scripts, call.cwd, depth, &[timing]);
            }
            _ if expands(call.verb) && call.args.iter().any(|arg| arg == "push") => {
                return self.git(call.args, git, depth);
            }
            _ => {}
        }
        None
    }

    /// Inspect scripts that run under what their starting command established.
    fn within(
        &mut self,
        git: &Git,
        scripts: &[impl AsRef<str>],
        cwd: Option<&Path>,
        depth: u8,
        timings: &[ShellTiming],
    ) -> Option<String> {
        let before = std::mem::replace(&mut self.around, git.clone());
        let found = self.nested(scripts, cwd, depth, timings);
        self.around = before;
        found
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
                "--config-env" => {
                    git.overridden |= names_hook_setting(next);
                    git.fed = true;
                }
                "--git-dir" | "--work-tree" => git.moved = true,
                "--namespace" => git.fed = true,
                other => {
                    taken = 1;
                    git.fed = true;
                    if let Some(value) = other.strip_prefix("--config-env=") {
                        git.overridden |= names_hook_setting(value);
                    } else if other.starts_with("--git-dir=") || other.starts_with("--work-tree=") {
                        git.moved = true;
                    }
                }
            }
            at += taken;
        }
        if git.moved {
            git.cwd = None;
            git.overridden = true;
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
    fn alias(&mut self, name: &str, rest: &[String], mut git: Git, depth: u8) -> Option<String> {
        let Some(value) = target::setting(&git, &format!("alias.{name}")) else {
            // An alias of a repository that cannot be read may be any push.
            let unread = git.cwd.is_none() && !expands(name) && !target::is_command(name);
            return unread.then(|| REFUSAL.to_owned());
        };
        git.fed = true;
        let rest = rest.iter().map(String::as_str);
        if let Some(script) = value.strip_prefix('!') {
            let tail = shlex::try_join(rest).ok()?;
            let script = format!("{script} {tail}");
            let cwd = git.cwd.as_deref();
            return self.within(&git, &[script], cwd, depth, &[ShellTiming::Bash]);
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

    /// Require a grant for hook suppression on every ref and screen protected dry runs.
    fn push(&self, args: &[String], git: &Git) -> Option<String> {
        let push = Push::read(args);
        let hidden = self.mentions && args.iter().any(|arg| expands(arg));
        let altered = git.overridden || self.overridden || hidden;
        if push.no_verify || altered || target::hooks_disabled(git) {
            let granted = push.no_verify
                && !altered
                && self.owner.is_some_and(|owner| {
                    eligible::scope(&push, git).is_some_and(|(reference, workspace)| {
                        let scope = Scope::Push {
                            reference: &reference,
                            workspace: &workspace,
                        };
                        (self.lookup)(owner, scope).as_deref() == Some(&reference)
                    })
                });
            return (!granted).then(|| REFUSAL.to_owned());
        }
        (push.dry_run && !target::unprotected(&push, git)).then(|| DRY_RUN.to_owned())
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
    // Git takes an unambiguous beginning of a long option.
    let begins = |full: &str| {
        args.iter()
            .any(|arg| arg.len() > 4 && full.starts_with(arg.as_str()))
    };
    if has(&["remove-section", "rename-section"])
        || begins("--remove-section")
        || begins("--rename-section")
    {
        return args.iter().any(|arg| arg.eq_ignore_ascii_case("core"));
    }
    let Some(at) = args
        .iter()
        .position(|arg| arg.eq_ignore_ascii_case("core.hooksPath"))
    else {
        return false;
    };
    has(&["unset"])
        || begins("--unset-all")
        || (at + 1 < args.len() && !has(&["--get", "--get-all", "get"]))
}

#[cfg(test)]
mod tests;
