//! The one renderer of a restart prompt: exactly one current restart directive, then the body
//! of the source prompt. Used by the lifecycle launch, the launcher's preamble and
//! `pg-spawnd session-lifecycle restart-prompt`.

use crate::session::paths::shell_quote;
use pg_worker_core::run::record_io::atomic_write_private_in_existing_dir;
use std::{fs, io, path::Path};

/// How every restart directive line starts.
const PREFIX: &str = "Restart from handoff ";
/// The sentence the launcher adds when it overrides outdated prompt text.
pub(crate) const WINS: &str =
    "This preamble is current and wins over any older handoff path, caps or window named below.";
const USAGE: &str = "usage: session-lifecycle restart-prompt --role ROLE --handoff PATH [--original PATH | --minimal] --output PATH";

/// The directive naming `handoff` for `role`, without a line end.
pub(crate) fn directive(role: &str, handoff: &Path) -> String {
    format!(
        "{PREFIX}{}. Run `plangraph resume-digest --role {}` first.",
        handoff.display(),
        shell_quote(role)
    )
}

/// The directive, a blank line and the body of `original`.
pub(crate) fn render(role: &str, handoff: &Path, original: &str) -> String {
    format!("{}\n\n{}", directive(role, handoff), body(original))
}

/// The first line of `text` with its line end, and what follows it.
fn first_line(text: &str) -> (&str, &str) {
    text.split_at(text.find('\n').map_or(text.len(), |end| end + 1))
}

/// `text` without a byte order mark and without any leading blank line, restart directive
/// or preamble that an earlier restart generated behind its directive.
pub(crate) fn body(text: &str) -> &str {
    let mut rest = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut after_directive = false;
    while !rest.is_empty() {
        let (line, tail) = first_line(rest);
        if line.trim().is_empty() {
            rest = tail;
        } else if line.starts_with(PREFIX) {
            rest = tail;
            after_directive = true;
        } else {
            match after_directive.then(|| after_preamble(rest)).flatten() {
                Some(tail) => rest = tail,
                None => break,
            }
            after_directive = false;
        }
    }
    rest
}

/// What follows a complete `Model:`, `Effort:`, `Caps:` block (and its override sentence);
/// None unless `text` starts with the whole block.
fn after_preamble(text: &str) -> Option<&str> {
    let (model, rest) = first_line(text);
    let (effort, rest) = first_line(rest);
    let (caps, rest) = first_line(rest);
    let caps = caps.trim_end();
    let generated = model.starts_with("Model: ")
        && effort.starts_with("Effort: ")
        && caps.starts_with("Caps: handoff ")
        && caps.contains(", hard ")
        && caps.ends_with('.');
    let (line, tail) = first_line(rest);
    generated.then(|| if line.trim_end() == WINS { tail } else { rest })
}

/// `restart-prompt`: write the prompt to `--output`. A failure leaves an old output as it was.
pub(super) fn command(args: &[String]) -> i32 {
    let (mut role, mut handoff, mut original, mut output) = (None, None, None, None);
    let mut minimal = false;
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let slot = match flag.as_str() {
            "--minimal" => {
                minimal = true;
                continue;
            }
            "--role" => &mut role,
            "--handoff" => &mut handoff,
            "--original" => &mut original,
            "--output" => &mut output,
            _ => return usage(),
        };
        match args.next() {
            Some(value) if !value.is_empty() => *slot = Some(value),
            _ => return usage(),
        }
    }
    let (Some(role), Some(handoff), Some(output)) = (role, handoff, output) else {
        return usage();
    };
    if minimal && original.is_some() {
        return usage();
    }
    let source = match original.map(|path| (path, fs::read_to_string(path))) {
        None => String::new(),
        Some((_, Ok(text))) => text,
        Some((path, Err(error))) => {
            let kind = if error.kind() == io::ErrorKind::NotFound {
                "original_missing"
            } else {
                "original_unreadable"
            };
            eprintln!("session-lifecycle: {kind}: {path}: {error}");
            return 1;
        }
    };
    let prompt = render(role, Path::new(handoff), &source);
    // A bare file name is written in the current directory.
    let output = Path::new(".").join(output);
    match atomic_write_private_in_existing_dir(&output, prompt.as_bytes()) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!(
                "session-lifecycle: cannot write {}: {error}",
                output.display()
            );
            1
        }
    }
}

fn usage() -> i32 {
    eprintln!("{USAGE}");
    2
}
