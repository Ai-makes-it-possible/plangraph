//! Interpret the shared shell lexer output for script writes and execution.
use super::{paths::Context, register, writes, Call, Rule};
use crate::{
    shell_argv::{
        directory_builtin, scoped_invocation, shell_scripts, shell_time_modes, ShellTiming,
    },
    shell_words::{base, policy_steps, CommandStep, INPUT_REDIRECT, OUTPUT_REDIRECT},
};
use std::path::Path;

#[derive(Default)]
struct Syntax {
    input: Vec<String>,
    output: Vec<String>,
    process_input: bool,
    here_doc: bool,
    shebang: bool,
    timed: usize,
    incoming: bool,
}

struct Check<'a> {
    register: &'a register::Snapshot,
    main: &'a Path,
}

/// Classify one Bash call, retaining writes until the end of the entire call.
pub(super) fn inspect(
    command: &str,
    context: Context<'_>,
    register: &register::Snapshot,
    main: &Path,
    call: &mut Call,
) {
    if command.contains('\0') {
        call.rules.extend([Rule::G1, Rule::G2]);
        return;
    }
    Check { register, main }.scan(command, context, ShellTiming::Bash, 0, call);
}

impl Check<'_> {
    /// Apply directory and variable changes only to the shell scope they affect.
    fn scan(
        &self,
        command: &str,
        mut context: Context<'_>,
        timing: ShellTiming,
        depth: usize,
        call: &mut Call,
    ) {
        if depth > 4 {
            call.rules.extend([Rule::G1, Rule::G2]);
            return;
        }
        let mut stack = Vec::new();
        let mut syntax = Syntax::default();
        let mut from_pipeline = false;
        let mut steps = policy_steps(command, timing).into_iter().peekable();
        while let Some(step) = steps.next() {
            let words = match step {
                CommandStep::Words(words) => words,
                CommandStep::HereDoc { shebang } => {
                    syntax.here_doc = true;
                    syntax.shebang |= shebang;
                    continue;
                }
                CommandStep::ProcessInput => {
                    syntax.process_input = true;
                    continue;
                }
                CommandStep::ShellTime(end) => {
                    syntax.timed = end;
                    continue;
                }
                CommandStep::Pipeline => {
                    from_pipeline = true;
                    continue;
                }
                _ => continue,
            };
            let mut tokens = std::mem::take(&mut syntax);
            tokens.incoming = std::mem::take(&mut from_pipeline);
            let pipeline = tokens.incoming || matches!(steps.peek(), Some(CommandStep::Pipeline));
            match words.as_slice() {
                [word] if word == "(" => stack.push(context.clone()),
                [word] if word == ")" => {
                    if let Some(previous) = stack.pop() {
                        context = previous;
                    }
                }
                _ => self.simple(words, &mut context, tokens, pipeline, depth, call),
            }
        }
    }

    /// Resolve redirects in the calling directory and operands in the invoked directory.
    fn simple(
        &self,
        words: Vec<String>,
        outer: &mut Context<'_>,
        mut syntax: Syntax,
        pipeline: bool,
        depth: usize,
        call: &mut Call,
    ) {
        let mut args = Vec::with_capacity(words.len());
        let mut tokens = words.into_iter();
        while let Some(token) = tokens.next() {
            match token.as_str() {
                INPUT_REDIRECT => syntax.input.push(tokens.next().unwrap_or_default()),
                OUTPUT_REDIRECT => syntax.output.push(tokens.next().unwrap_or_default()),
                _ => args.push(token),
            }
        }
        let (index, local, directories) = scoped_invocation(&args, syntax.timed);
        let mut inner = outer.clone();
        inner.assign(&args[..index]);
        for dir in directories {
            inner.change(crate::shell_argv::DirectoryBuiltin::Cd(dir, true));
        }
        let word = args.get(index).map(String::as_str).unwrap_or("");
        let verb = base(word);
        let operands: Vec<_> = args.iter().skip(index + 1).map(String::as_str).collect();
        let scripted_output = syntax.shebang
            || matches!(verb, "printf" | "echo")
                && operands.iter().any(|word| word.starts_with("#!"));
        for file in &syntax.output {
            call.write(outer, file, scripted_output);
        }
        writes::check_shell(verb, &operands, syntax.here_doc, &inner, call);
        self.execution(
            word,
            &args[index.saturating_add(1).min(args.len())..],
            &inner,
            &syntax,
            depth,
            call,
        );

        if local && !pipeline {
            if word.is_empty() || matches!(verb, "export" | "readonly") {
                outer.assign(&args);
            } else if let Some(action) = directory_builtin(verb, &args[index + 1..]) {
                outer.change(action);
            } else if verb == "unset" || verb == "read" {
                outer.forget(&operands);
            }
        }
    }

    /// Check files given to interpreters as well as direct executable invocation.
    fn execution(
        &self,
        word: &str,
        args: &[String],
        context: &Context<'_>,
        syntax: &Syntax,
        depth: usize,
        call: &mut Call,
    ) {
        let verb = base(word);
        let shell = matches!(verb, "bash" | "sh" | "dash" | "zsh" | "ksh" | "fish");
        if shell {
            if syntax.incoming || syntax.process_input {
                call.rules.insert(Rule::G2);
            }
            for file in &syntax.input {
                self.run_file(context.resolve(file), context, call);
            }
            let scripts = shell_scripts(args);
            if !scripts.is_empty() {
                for script in scripts {
                    let script = script.replace('\0', "");
                    if !short_inline(&script) {
                        call.rules.insert(Rule::G2);
                    }
                    for &timing in shell_time_modes(verb) {
                        self.scan(&script, context.clone(), timing, depth + 1, call);
                    }
                }
                return;
            }
        }
        let words: Vec<_> = args.iter().map(String::as_str).collect();
        if verb == "eval" {
            self.scan(
                &args.join(" ").replace('\0', ""),
                context.clone(),
                ShellTiming::Bash,
                depth + 1,
                call,
            );
        } else if shell || interpreter(verb) || matches!(verb, "." | "source") {
            if let Some(file) = script_operand(verb, &words) {
                self.run_file(context.resolve(file), context, call);
            }
        } else if verb == "systemd-run" {
            let commands = writes::operands(
                &words,
                "up",
                &[
                    "--unit",
                    "--property",
                    "--slice",
                    "--working-directory",
                    "--setenv",
                    "--on-calendar",
                    "--on-active",
                    "--timer-property",
                ],
            );
            if let Some((command, _)) = commands.split_first() {
                self.direct(command, context, call);
            }
        } else {
            self.direct(word, context, call);
        }
    }

    /// Recognize explicit paths, expanded command names and managed PATH executables.
    fn direct(&self, word: &str, context: &Context<'_>, call: &mut Call) {
        if word.is_empty() || word == "--" {
            return;
        }
        if word.contains('/') || word.contains('$') {
            let path = context.resolve(word);
            if path.as_deref().is_none_or(|path| {
                super::paths::is_script(path).unwrap_or(true) || call.written.contains(path)
            }) {
                self.run_file(path, context, call);
            }
        } else if let Some(path) = context.command(word) {
            if !word.starts_with("pg-") && word != "plangraph" {
                self.run_file(Some(path), context, call);
            }
        }
    }

    /// Require the registered hash of the actual file at the resolved location.
    fn run_file(&self, path: Option<std::path::PathBuf>, context: &Context<'_>, call: &mut Call) {
        let reason = match path {
            None => Some("script path unresolved"),
            Some(path) if !context.watched(&path) => None,
            Some(path) if call.written.contains(&path) => Some("call writes and runs the file"),
            Some(path) => match register::hash(&path) {
                Ok(hash) => self.register.reason(&hash, self.main),
                Err(_) => Some("script hash unavailable"),
            },
        };
        if let Some(reason) = reason {
            call.rules.insert(Rule::G2);
            call.expiry = Some(reason);
        }
    }
}

/// Interpreter names that can run an external file.
fn interpreter(verb: &str) -> bool {
    matches!(
        verb,
        "python"
            | "python2"
            | "python3"
            | "pypy"
            | "node"
            | "nodejs"
            | "bun"
            | "deno"
            | "ruby"
            | "perl"
            | "lua"
            | "Rscript"
            | "pwsh"
    ) || verb.strip_prefix("python").is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix
                .bytes()
                .all(|byte| byte.is_ascii_digit() || byte == b'.')
    })
}

/// Identify the file a live process executes, using the same interpreter operand rules.
pub fn process_script(executable: &Path, argv: &[&str], cwd: &Path) -> Option<std::path::PathBuf> {
    let verb = executable.file_name()?.to_str()?;
    let name =
        if interpreter(verb) || matches!(verb, "bash" | "sh" | "dash" | "zsh" | "ksh" | "fish") {
            Path::new(script_operand(verb, argv.get(1..)?)?)
        } else {
            executable
        };
    cwd.join(name).canonicalize().ok()
}

/// Read the first script operand, stopping at interpreter-specific inline/query modes.
fn script_operand<'a>(verb: &str, args: &[&'a str]) -> Option<&'a str> {
    let mut rest = args.iter().copied();
    while let Some(word) = rest.next() {
        if word == "--" {
            return rest.next();
        }
        if !word.starts_with('-') {
            return Some(word);
        }
        if matches!(word, "-" | "--help" | "--version") {
            return None;
        }
        if word.starts_with("-e")
            || word.starts_with("-c")
            || word.starts_with("-m")
            || word.starts_with("--eval")
            || word.starts_with("--print")
            || verb == "perl" && word.starts_with('-') && word.contains('e')
        {
            return None;
        }
        if matches!(word, "-o" | "-O" | "-W" | "-I" | "--rcfile" | "--init-file") {
            rest.next();
        }
    }
    None
}

/// Short inline shell commands still go through regular write and run inspection.
fn short_inline(text: &str) -> bool {
    text.lines().take(26).count() <= 25
        && !policy_steps(text, ShellTiming::Bash).iter().any(|step| {
            matches!(step,
            CommandStep::Words(words) if words.first().is_some_and(|first|
                matches!(first.as_str(), "for" | "while" | "until" | "select")))
        })
}
