//! The one composer of a recycled session's restart prompt. Lifecycle launches, the launcher's
//! own preamble and `session-lifecycle restart-prompt` all render through it.

use crate::session::paths::shell_quote;
use pg_worker_core::run::record_io::atomic_write_private;
use std::{
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

const DIRECTIVE: &str = "Restart from handoff ";
pub(super) const WINS: &str =
    "This preamble is current and wins over any older handoff path, caps or window named below.\n";
const USAGE: &str = "usage: session-lifecycle restart-prompt --role ROLE --handoff PATH [--original PATH | --minimal] --output PATH";

/// The restart line that names `handoff`.
pub(super) fn directive(role: &str, handoff: &Path) -> String {
    format!(
        "{DIRECTIVE}{}. Run `plangraph resume-digest --role {}` first.\n",
        handoff.display(),
        shell_quote(role)
    )
}

/// `original` from its first substantive line on: without a BOM, leading empty lines, earlier
/// restart lines and the preamble a launcher generated directly below one.
pub(super) fn body(original: &str) -> &str {
    let mut rest = original.strip_prefix('\u{feff}').unwrap_or(original);
    while !rest.is_empty() {
        let (line, after) = first_line(rest);
        if line.trim().is_empty() {
            rest = after;
        } else if line.starts_with(DIRECTIVE) {
            rest = without_preamble(after);
        } else {
            break;
        }
    }
    rest
}

fn first_line(text: &str) -> (&str, &str) {
    let (line, rest) = text.split_once('\n').unwrap_or((text, ""));
    (line.strip_suffix('\r').unwrap_or(line), rest)
}

/// Skip a complete Model, Effort, Caps block and its warning sentence; anything else stays.
fn without_preamble(text: &str) -> &str {
    let mut start = text;
    while !start.is_empty() && first_line(start).0.trim().is_empty() {
        start = first_line(start).1;
    }
    let (model, rest) = first_line(start);
    let (effort, rest) = first_line(rest);
    let (caps, rest) = first_line(rest);
    let generated = model.starts_with("Model: ")
        && effort.starts_with("Effort: ")
        && caps.starts_with("Caps: handoff ")
        && caps.contains(", hard ")
        && caps.ends_with('.');
    if !generated {
        return text;
    }
    let (warning, after_warning) = first_line(rest);
    if warning == WINS.trim_end() {
        after_warning
    } else {
        rest
    }
}

/// The restart prompt for `handoff`, with the body of `original` when one is named. A named
/// original that cannot be read is an error, never an empty body.
pub(super) fn render(
    role: &str,
    handoff: &Path,
    original: Option<&Path>,
) -> Result<String, String> {
    let text = match original {
        None => String::new(),
        Some(path) => fs::read_to_string(path).map_err(|error| {
            let reason = if error.kind() == io::ErrorKind::NotFound {
                "original_missing"
            } else {
                "original_unreadable"
            };
            format!("{reason}: {}", path.display())
        })?,
    };
    let mut prompt = directive(role, handoff);
    let body = body(&text);
    if !body.is_empty() {
        prompt.push('\n');
        prompt.push_str(body);
    }
    Ok(prompt)
}

/// Publish a rendered prompt; a failed write leaves the earlier file.
pub(super) fn publish(output: &Path, prompt: &str) -> io::Result<()> {
    atomic_write_private(output, prompt.as_bytes())
}

pub(super) fn restart_path(state: &Path, role: &str) -> PathBuf {
    state.join("launch").join(format!("{role}.restart.md"))
}

/// Stage a ready prompt in the destination directory for atomic publication.
pub(super) fn stage(output: &Path, prompt: &str) -> io::Result<tempfile::NamedTempFile> {
    let parent = output.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    staged.write_all(prompt.as_bytes())?;
    Ok(staged)
}

/// Hold the previous prompt by inode until the attempted spawn has a definite result.
pub(super) struct Previous {
    path: PathBuf,
    saved: Option<tempfile::TempDir>,
}

impl Previous {
    pub(super) fn save(path: PathBuf) -> io::Result<Self> {
        let saved = match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() || metadata.is_symlink() => {
                let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
                let dir = tempfile::Builder::new()
                    .permissions(fs::Permissions::from_mode(0o700))
                    .tempdir_in(parent)?;
                fs::hard_link(&path, dir.path().join("previous"))?;
                Some(dir)
            }
            Ok(_) => return Err(io::Error::other("restart prompt is not a file")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        Ok(Self { path, saved })
    }

    pub(super) fn publish(self, staged: tempfile::NamedTempFile) -> io::Result<Published> {
        let file = staged.persist(&self.path).map_err(|error| error.error)?;
        Ok(Published {
            previous: self,
            file,
        })
    }
}

pub(in crate::session) struct Published {
    previous: Previous,
    file: File,
}

impl Published {
    /// Roll back only our publication, preserving the original inode and mode.
    pub(in crate::session) fn restore(self) -> io::Result<()> {
        let path = &self.previous.path;
        let current = fs::symlink_metadata(path)?;
        let published = self.file.metadata()?;
        if (current.dev(), current.ino()) != (published.dev(), published.ino()) {
            return Err(io::Error::other(
                "published restart prompt changed before rollback",
            ));
        }
        if let Some(saved) = &self.previous.saved {
            fs::rename(saved.path().join("previous"), path)
        } else {
            fs::remove_file(path)
        }
    }
}

/// `session-lifecycle restart-prompt`: the call an external watchdog makes instead of composing.
pub(super) fn command(args: &[String]) -> i32 {
    let (mut role, mut handoff, mut original, mut output) = (None, None, None, None);
    let mut minimal = false;
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let slot = match flag.as_str() {
            "--minimal" if !minimal => {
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
            Some(value) if slot.is_none() && !value.is_empty() => *slot = Some(value.clone()),
            _ => return usage(),
        }
    }
    let (Some(role), Some(handoff), Some(output)) = (role, handoff, output) else {
        return usage();
    };
    if minimal && original.is_some() {
        return usage();
    }
    let original = original.map(PathBuf::from);
    let written = render(&role, Path::new(&handoff), original.as_deref()).and_then(|prompt| {
        publish(Path::new(&output), &prompt)
            .map_err(|error| format!("output_unwritable: {output}: {error}"))
    });
    match written {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("session-lifecycle: {error}");
            1
        }
    }
}

fn usage() -> i32 {
    eprintln!("{USAGE}");
    2
}
