//! Bounded, read-only access to the files a card or a child record names. Secret-like files
//! are never read and every line that leaves this module for a reader is redacted.

use super::Places;
use std::{
    fs,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

/// The most of a card that is read.
const CARD_MAX_BYTES: u64 = 65536;
/// The part of a log or status file that is looked at.
pub(super) const TAIL_BYTES: u64 = 4096;

/// True for files the fleet tooling never reads: `*.token`, `*.dsn`, `.credentials*` and the
/// plangraph configuration (its `liveness/` excepted), under `~/.config` and under the
/// configured directory. Links are followed; a path that cannot be resolved for another reason
/// than absence counts as one.
pub(super) fn secret_path(path: &Path, places: &Places) -> bool {
    let real = match fs::canonicalize(path) {
        Ok(real) => real,
        Err(error) if error.kind() == io::ErrorKind::NotFound => path.to_path_buf(),
        Err(_) => return true,
    };
    let named = [path, &real].iter().any(|p| {
        p.file_name().is_some_and(|name| {
            let name = name.to_string_lossy();
            name.ends_with(".token") || name.ends_with(".dsn") || name.starts_with(".credentials")
        })
    });
    named
        || [&places.home.join(".config/plangraph"), &places.config]
            .into_iter()
            .any(|config| {
                let config = fs::canonicalize(config).unwrap_or_else(|_| config.clone());
                real.strip_prefix(config)
                    .is_ok_and(|rest| !rest.starts_with("liveness"))
            })
}

/// The card's text, or why it cannot or must not be read.
pub(super) fn read_card(path: &Path, places: &Places) -> Result<String, String> {
    let shown = path.display();
    if secret_path(path, places) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        return Err(format!("refusing to read {name}: secret-like file"));
    }
    let regular = fs::metadata(path).map_err(|e| format!("cannot read {shown}: {e}"))?;
    if !regular.is_file() {
        return Err(format!("cannot read {shown}: not a regular file"));
    }
    let mut raw = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(CARD_MAX_BYTES + 1).read_to_end(&mut raw))
        .map_err(|e| format!("cannot read {shown}: {e}"))?;
    if raw.len() as u64 > CARD_MAX_BYTES {
        return Err(format!(
            "card is larger than {CARD_MAX_BYTES} bytes (max 40 lines)"
        ));
    }
    let text = String::from_utf8_lossy(&raw);
    // A byte order mark must not hide the header.
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}

/// Control characters and secret-shaped text removed.
pub(crate) fn scrub(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    pg_worker_core::redact::redact(&flat)
}

/// The redacted form of consecutive lines of one file. They are redacted as one text, so a
/// value wrapped over several lines is recognised before any one line is picked.
fn scrub_lines(lines: &[String]) -> Vec<String> {
    let flat: Vec<String> = lines
        .iter()
        .map(|line| {
            line.chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect()
        })
        .collect();
    pg_worker_core::redact::redact(&flat.join("\n"))
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

/// The end of a file.
pub(super) struct Tail {
    /// The line the window cut: it is judged for errors and never quoted, so half a
    /// credential never reaches a reader.
    pub cut: Option<String>,
    lines: Vec<String>,
}

impl Tail {
    /// From the lines of a window; `cut` says that the file is larger than the window.
    pub fn new<'a>(cut: bool, lines: impl Iterator<Item = &'a str>) -> Self {
        let mut lines = lines.map(str::trim);
        let mut first = cut.then(|| lines.next().unwrap_or_default().to_owned());
        let mut lines: Vec<String> = lines
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        // What continues the cut line belongs to it.
        while let Some(part) = first.as_mut() {
            if !part.ends_with('\\') || lines.is_empty() {
                break;
            }
            part.push(' ');
            part.push_str(&lines.remove(0));
        }
        Self { cut: first, lines }
    }

    /// The whole non-blank lines as written: to judge, never to show.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// The whole non-blank lines, secrets withheld.
    pub fn redacted(&self) -> Vec<String> {
        scrub_lines(&self.lines)
    }
}

/// The end of a regular local file.
pub(super) fn read_tail(path: &Path) -> io::Result<Tail> {
    let size = fs::metadata(path)?.len();
    let mut file = fs::File::open(path)?;
    file.seek(SeekFrom::Start(size.saturating_sub(TAIL_BYTES + 1)))?;
    let mut data = Vec::new();
    file.take(TAIL_BYTES + 1).read_to_end(&mut data)?;
    Ok(Tail::new(
        size > TAIL_BYTES,
        String::from_utf8_lossy(&data).split('\n'),
    ))
}

/// The last line of a status file for a reader: at most 160 characters, `-` when there is none.
pub(super) fn shown_line(tail: &Tail) -> String {
    match tail.redacted().pop() {
        Some(line) => line.chars().take(160).collect(),
        None if tail.cut.as_ref().is_some_and(|cut| !cut.is_empty()) => {
            "(last line too long to show)".into()
        }
        None => "-".into(),
    }
}

/// `~/x` under `home`, every other path as written.
pub(super) fn expand(path: &str, home: &Path) -> PathBuf {
    path.strip_prefix("~/")
        .map_or_else(|| PathBuf::from(path), |rest| home.join(rest))
}
