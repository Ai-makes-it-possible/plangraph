//! Bounded, read-only access to the files a card or a child record names. Secret-like files
//! are never read and every line that leaves this module for a reader is redacted.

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
/// plangraph configuration (its `liveness/` excepted). Links are followed; a path that cannot
/// be resolved for another reason than absence counts as one.
pub(super) fn secret_path(path: &Path, home: &Path) -> bool {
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
    let config = home.join(".config/plangraph");
    let config = fs::canonicalize(&config).unwrap_or(config);
    named
        || real
            .strip_prefix(config)
            .is_ok_and(|rest| !rest.starts_with("liveness"))
}

/// The card's text, or why it cannot or must not be read.
pub(super) fn read_card(path: &Path, home: &Path) -> Result<String, String> {
    let shown = path.display();
    if secret_path(path, home) {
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

/// The non-blank lines of the final part of a file whose last `TAIL_BYTES + 1` bytes are
/// `data` and whose size is `size`. A line cut by the window is dropped, so half a credential
/// never reaches the redactor.
pub(super) fn tail_lines(size: u64, data: &[u8]) -> Vec<String> {
    let data = if size > TAIL_BYTES {
        match data.iter().position(|byte| *byte == b'\n') {
            Some(end) => &data[end + 1..],
            None => &[],
        }
    } else {
        data
    };
    String::from_utf8_lossy(data)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The end of a regular local file as non-blank lines.
pub(super) fn read_tail(path: &Path) -> io::Result<Vec<String>> {
    let size = fs::metadata(path)?.len();
    let mut file = fs::File::open(path)?;
    file.seek(SeekFrom::Start(size.saturating_sub(TAIL_BYTES + 1)))?;
    let mut data = Vec::new();
    file.take(TAIL_BYTES + 1).read_to_end(&mut data)?;
    Ok(tail_lines(size, &data))
}

/// The last line of a status file for a reader: at most 160 characters, `-` when there is none.
pub(super) fn shown_line(lines: &[String]) -> String {
    lines.last().map_or_else(
        || "-".into(),
        |line| scrub(line).chars().take(160).collect(),
    )
}

/// `~/x` under `home`, every other path as written.
pub(super) fn expand(path: &str, home: &Path) -> PathBuf {
    path.strip_prefix("~/")
        .map_or_else(|| PathBuf::from(path), |rest| home.join(rest))
}
