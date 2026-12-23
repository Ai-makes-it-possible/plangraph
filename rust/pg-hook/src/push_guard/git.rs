//! Read one `git` call: what it pushes, how it skips the checks and where that lands.
use super::{judge, push, shell, Judgement};
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// What surrounds one `git` call.
pub(super) struct Call {
    /// The directory it runs in, when the command spells it out.
    pub cwd: Option<PathBuf>,
    /// A skip that assignments or earlier commands set up.
    pub skip: Option<&'static str>,
    /// `xargs` appends operands that the command does not show.
    pub piped_arguments: bool,
    pub depth: u8,
}

/// What one `git` call means for the guard.
pub(super) enum Effect {
    None,
    Refuse(String),
    /// The call skips the checks of every later push of the same command.
    Skip(&'static str),
}

const HOOKS_KEY: &str = "core.hookspath";
pub(super) const HOOKS_SKIP: &str = "a core.hooksPath override";

/// A word the command does not spell out.
pub(super) fn dynamic(word: &str) -> bool {
    word.contains(['$', '`'])
}

/// Whether a refspec or branch name writes a branch the rule protects.
pub(super) fn protected(spec: &str) -> bool {
    let destination = spec.rsplit(':').next().unwrap_or(spec);
    judge(destination.trim_start_matches('+')) != Judgement::Unprotected
}

/// The checkout a call works on: its directory and the options that move it.
pub(super) struct Checkout {
    cwd: Option<PathBuf>,
    options: Vec<String>,
}

impl Checkout {
    /// The output of one read-only git query, or nothing when it fails or the place is unknown.
    pub(super) fn query(&self, args: &[&str]) -> Option<String> {
        let output = Command::new("git")
            .current_dir(self.cwd.as_ref()?)
            .args(&self.options)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let text = String::from_utf8(output.stdout).ok()?;
        output.status.success().then(|| text.trim().to_owned())
    }

    /// The configured value of `key`, if any.
    pub(super) fn config(&self, key: &str) -> Option<String> {
        self.query(&["config", "--get", key])
    }

    /// The branch HEAD is on.
    pub(super) fn branch(&self) -> Option<String> {
        self.query(&["symbolic-ref", "--quiet", "--short", "HEAD"])
    }

    /// The configured hooks directory holds no pre-push hook although the repository ships one,
    /// or it is switched off.
    pub(super) fn hooks_skipped(&self) -> bool {
        let Some(value) = self.query(&["config", "--path", "--get", "core.hooksPath"]) else {
            return false;
        };
        let Some(top) = self.query(&["rev-parse", "--show-toplevel"]) else {
            return false;
        };
        let top = PathBuf::from(top);
        let ships =
            top.join("tools/hooks/pre-push").is_file() || matches!(&*value, "" | "/dev/null");
        ships && !top.join(value).join("pre-push").is_file()
    }
}

/// Judge one `git` call, given the words after `git`.
pub(super) fn inspect(args: &[String], call: &Call) -> Effect {
    let mut checkout = Checkout {
        cwd: call.cwd.clone(),
        options: Vec::new(),
    };
    let mut skip = call.skip;
    let mut aliases = Vec::new();
    let mut words = args.iter();
    let verb = loop {
        let Some(word) = words.next() else {
            return Effect::None;
        };
        let mut config = |setting: Option<&str>| {
            let Some(setting) = setting else { return };
            let (key, value) = setting.split_once('=').unwrap_or((setting, ""));
            let key = key.to_ascii_lowercase();
            if key == HOOKS_KEY || dynamic(&key) {
                skip = skip.or(Some(HOOKS_SKIP));
            } else if let Some(alias) = key.strip_prefix("alias.") {
                aliases.push((alias.to_owned(), value.to_owned()));
            }
        };
        match word.as_str() {
            "-C" => {
                let next = words.next();
                checkout.cwd = next.and_then(|path| shell::join(checkout.cwd.as_deref(), path));
            }
            "-c" | "--config-env" => config(words.next().map(String::as_str)),
            "--git-dir" | "--work-tree" => {
                checkout.options.push(word.clone());
                checkout.options.extend(words.next().cloned());
            }
            "--namespace" | "--super-prefix" | "--attr-source" | "--shallow-file" => {
                words.next();
            }
            option if option.starts_with("--config-env=") => {
                config(option.strip_prefix("--config-env="));
            }
            option if option.starts_with("--git-dir=") || option.starts_with("--work-tree=") => {
                checkout.options.push(word.clone());
            }
            option if option.starts_with('-') => {}
            verb => break verb,
        }
    };
    let rest: Vec<String> = words.cloned().collect();
    match verb {
        "push" => push::inspect(&rest, &checkout, skip, call.piped_arguments),
        // It never runs a hook.
        "send-pack" => push::inspect(
            &rest,
            &checkout,
            Some("git send-pack"),
            call.piped_arguments,
        ),
        "config" => hooks_write(&rest),
        _ => alias(verb, &rest, &checkout, call, skip, &aliases),
    }
}

/// A `git config` that moves the hooks away from the repository's own directory.
fn hooks_write(args: &[String]) -> Effect {
    let Some(at) = args
        .iter()
        .position(|word| word.eq_ignore_ascii_case(HOOKS_KEY))
    else {
        return Effect::None;
    };
    if args
        .iter()
        .any(|word| matches!(&**word, "get" | "--get" | "--get-all" | "--list"))
    {
        return Effect::None;
    }
    let unset = args
        .iter()
        .any(|word| matches!(&**word, "unset" | "--unset" | "--unset-all"));
    match args.get(at + 1) {
        Some(value) if value != "tools/hooks" => Effect::Skip(HOOKS_SKIP),
        None if unset => Effect::Skip(HOOKS_SKIP),
        _ => Effect::None,
    }
}

/// Follow an alias when the call could skip the checks through it.
fn alias(
    verb: &str,
    rest: &[String],
    checkout: &Checkout,
    call: &Call,
    skip: Option<&'static str>,
    aliases: &[(String, String)],
) -> Effect {
    let value = aliases
        .iter()
        .find(|(name, _)| name == verb)
        .map(|(_, value)| value.clone())
        .or_else(|| {
            let could_push = |word: &String| word == "--no-verify" || protected(word);
            (skip.is_some() || rest.is_empty() || rest.iter().any(could_push))
                .then(|| checkout.config(&format!("alias.{verb}")))
                .flatten()
        });
    let Some(value) = value.filter(|_| call.depth < 4) else {
        return Effect::None;
    };
    if let Some(script) = value.strip_prefix('!') {
        let script = format!("{script} {}", rest.join(" "));
        return shell::walk(&script, checkout.cwd.clone(), skip, call.depth + 1)
            .map_or(Effect::None, Effect::Refuse);
    }
    let Some(mut expanded) = shlex::split(&value) else {
        return Effect::None;
    };
    expanded.extend_from_slice(rest);
    let next = Call {
        cwd: checkout.cwd.clone(),
        skip,
        piped_arguments: call.piped_arguments,
        depth: call.depth + 1,
    };
    inspect(&expanded, &next)
}
