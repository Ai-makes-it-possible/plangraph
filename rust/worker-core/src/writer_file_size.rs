//! Rule source: tools/check_file_size.py (measure, count_lines, read_allow,
//! parse_baseline, limit_violations, ratchet_violations). The product check measures the
//! run-changed tracked files; the data check measures every committed blob under `router/`.
use crate::workspace_resolver::git_command;
use std::{collections::BTreeMap, path::Path};

pub(super) const DEFAULT_LIMIT: i64 = 1000;
pub(super) const SPAWNER_DOC_CAP: i64 = 728;
/// The cap of a data repository (D-6507).
const DATA_LIMIT: i64 = 800;
const DATA_SCOPE: &str = "router/";

/// Lines of a text file, `None` for a binary one.
fn count(bytes: &[u8]) -> Option<i64> {
    let binary = bytes.iter().take(8192).any(|b| *b == 0);
    (!binary).then(|| lines(&String::from_utf8_lossy(bytes)).len() as i64)
}

/// Whether a baseline entry is new or higher than the one it must not exceed.
fn raised(previous: &BTreeMap<String, i64>, path: &str, count: i64) -> bool {
    previous.get(path).is_none_or(|old| count > *old)
}

fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = git_command(root)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args[0],
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out.stdout)
}

// Python str.splitlines includes these separators, and treats CRLF as one.
fn lines(text: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if matches!(
            c,
            '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{1c}'
                ..='\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}'
        ) {
            result.push(&text[start..i]);
            start = i + c.len_utf8();
            if c == '\r' && chars.peek().is_some_and(|(_, c)| *c == '\n') {
                start = chars.next().unwrap().0 + 1;
            }
        }
    }
    if start < text.len() {
        result.push(&text[start..]);
    }
    result
}

fn config(root: &Path, name: &str) -> Result<String, String> {
    let path = root.join(name);
    if !path.is_file() {
        return Ok(String::new());
    }
    std::fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .map_err(|e| format!("{name}: {e}"))
}

fn baseline(text: &str) -> Result<BTreeMap<String, i64>, String> {
    let mut counts = BTreeMap::new();
    for line in lines(text).into_iter().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.len() != 2 {
            return Err(".filesize-baseline: want path count".into());
        }
        let count = fields[1]
            .parse()
            .map_err(|_| ".filesize-baseline: invalid count")?;
        if counts.insert(fields[0].into(), count).is_some() {
            return Err(format!(".filesize-baseline: duplicate {}", fields[0]));
        }
    }
    Ok(counts)
}

pub(super) fn check(root: &Path, base: &str, head: &str) -> Result<(), String> {
    if base.is_empty() {
        return Err("no base".into());
    }
    // The recorded run base maps to Python's FILESIZE_REQUIRE_BASE, not its
    // optional local origin/main -> HEAD fallback. Resolve both range endpoints.
    let resolved = git(
        root,
        &["rev-parse", "--verify", &format!("{base}^{{commit}}")],
    )?;
    let resolved_head = git(
        root,
        &["rev-parse", "--verify", &format!("{head}^{{commit}}")],
    )?;
    if resolved == resolved_head {
        return Ok(());
    }
    let allow = config(root, ".filesize-allow")?;
    let mut allowed = std::collections::BTreeSet::new();
    for line in lines(&allow).into_iter().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.splitn(2, char::is_whitespace);
        let path = fields.next().unwrap();
        if fields.next().is_none_or(|s| s.trim().is_empty()) {
            return Err(format!(".filesize-allow: {path} needs a reason"));
        }
        if !allowed.insert(path) {
            return Err(format!(".filesize-allow: duplicate {path}"));
        }
    }
    let counts = baseline(&config(root, ".filesize-baseline")?)?;
    match git(root, &["show", &format!("{base}:.filesize-baseline")]) {
        Ok(bytes) => {
            let previous = baseline(&String::from_utf8_lossy(&bytes))?;
            for (path, count) in &counts {
                if raised(&previous, path, *count) {
                    return Err(format!(".filesize-baseline: {path} added or raised"));
                }
            }
        }
        Err(error) => {
            // A missing path is optional only when no current counts need a
            // ratchet. Object corruption and other git failures must still hold.
            let entry = git(root, &["ls-tree", base, "--", ".filesize-baseline"])?;
            if !entry.is_empty() {
                return Err(error);
            }
            if !counts.is_empty() {
                return Err(".filesize-baseline: no baseline at base".into());
            }
        }
    }
    let changed = git(
        root,
        &[
            "diff",
            "--name-only",
            "--diff-filter=d",
            "-z",
            base,
            head,
            "--",
        ],
    )?;
    let changed: std::collections::BTreeSet<_> = changed.split(|b| *b == 0).collect();
    // Never use quoted ls-files output: non-ASCII names must name real files.
    let tracked = git(root, &["ls-tree", "-r", "--name-only", "-z", head])?;
    for raw in tracked.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        if !changed.contains(raw) {
            continue;
        }
        let path = String::from_utf8_lossy(raw);
        // Python decodes git output and content with errors="replace". Invalid
        // names therefore refer to the replacement-character path, not raw bytes.
        let full = root.join(path.as_ref());
        if !full.is_file() {
            return Err(format!("{path}: missing changed path at head"));
        }
        if git(root, &["rev-parse", "HEAD"])? != git(root, &["rev-parse", head])? {
            return Err(format!("{path}: checkout is not at head"));
        }
        let name = path.rsplit('/').next().unwrap();
        if allowed.contains(path.as_ref())
            || path
                .split('/')
                .any(|p| matches!(p, "vendor" | "third_party" | "node_modules"))
            || [".lock", ".json", ".svg"].iter().any(|s| name.ends_with(s))
            || name.contains(".min.")
        {
            continue;
        }
        let bytes = std::fs::read(full).map_err(|e| format!("{path}: {e}"))?;
        let Some(count) = count(&bytes) else {
            continue;
        };
        let cap = if path == "docs/SPAWNER.md" {
            SPAWNER_DOC_CAP
        } else {
            DEFAULT_LIMIT.max(*counts.get(path.as_ref()).unwrap_or(&0))
        };
        if count > cap {
            return Err(format!("{path} {count} lines > {cap}"));
        }
    }
    Ok(())
}

/// Line counts of the committed text files under `router/`.
fn measure(repo: &Path, rev: &str) -> Result<BTreeMap<String, i64>, String> {
    let listing = git(
        repo,
        &["ls-tree", "-r", "-z", "--full-tree", rev, "--", DATA_SCOPE],
    )?;
    let mut counts = BTreeMap::new();
    for entry in listing.split(|b| *b == 0).filter(|entry| !entry.is_empty()) {
        let entry = std::str::from_utf8(entry).map_err(|_| "a tracked path is not UTF-8")?;
        let (meta, path) = entry.split_once('\t').ok_or("unreadable tree entry")?;
        let [_, "blob", object] = meta.split(' ').collect::<Vec<_>>()[..] else {
            return Err(format!("{path}: not a file that can be measured"));
        };
        if let Some(lines) = count(&git(repo, &["cat-file", "blob", object])?) {
            counts.insert(path.to_owned(), lines);
        }
    }
    Ok(counts)
}

/// The baseline committed at `rev`, `None` when there is no such file.
fn committed_baseline(repo: &Path, rev: &str) -> Result<Option<BTreeMap<String, i64>>, String> {
    let at = format!(".filesize-baseline at {rev}");
    let entry = git(
        repo,
        &["ls-tree", "--full-tree", rev, "--", ".filesize-baseline"],
    )?;
    if entry.is_empty() {
        return Ok(None);
    }
    if !entry.starts_with(b"100") {
        return Err(format!("{at} is not a regular file"));
    }
    let bytes = git(
        repo,
        &["cat-file", "blob", &format!("{rev}:.filesize-baseline")],
    )?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{at} is not UTF-8"))?;
    let entries = baseline(&text).map_err(|error| format!("{at}: {error}: malformed line"))?;
    if let Some(path) = entries.keys().find(|path| !path.starts_with(DATA_SCOPE)) {
        return Err(format!("{at}: {path} is not a file under {DATA_SCOPE}"));
    }
    Ok(Some(entries))
}

/// Return every size refusal for `head` of a data repository, judged against `base`.
pub fn check_data(repo: &Path, base: &str, head: &str) -> Result<Vec<String>, String> {
    let commit = |rev: &str| {
        let spec = format!("{rev}^{{commit}}");
        let found = git(repo, &["rev-parse", "--verify", "--end-of-options", &spec])?;
        String::from_utf8(found)
            .map(|sha| sha.trim().to_owned())
            .map_err(|_| format!("{rev}: not a commit name"))
    };
    let (base, head) = (commit(base)?, commit(head)?);
    let after = measure(repo, &head)?;
    let recorded = committed_baseline(repo, &head)?.unwrap_or_default();
    // Before a baseline exists, the over-cap files of the base are what it may record.
    let budget = match committed_baseline(repo, &base)? {
        Some(entries) => entries,
        None => measure(repo, &base)?
            .into_iter()
            .filter(|(_, lines)| *lines > DATA_LIMIT)
            .collect(),
    };
    let mut refusals = std::collections::BTreeSet::new();
    for (path, &lines) in after.iter().filter(|(_, lines)| **lines > DATA_LIMIT) {
        refusals.extend(match budget.get(path) {
            None => Some(format!(
                "{path}: {lines} lines is above the cap of {DATA_LIMIT}"
            )),
            Some(&allowed) if lines > allowed => Some(format!(
                "{path}: {lines} lines grew past its baseline {allowed}"
            )),
            Some(_) if recorded.get(path) == Some(&lines) => None,
            Some(_) => Some(format!(
                "{path}: record its {lines} lines in .filesize-baseline"
            )),
        });
    }
    for path in recorded.keys() {
        if !budget.contains_key(path) {
            refusals.insert(format!("{path}: .filesize-baseline may not gain an entry"));
        }
        if after.get(path).is_none_or(|&lines| lines <= DATA_LIMIT) {
            refusals.insert(format!("{path}: remove its entry from .filesize-baseline"));
        }
    }
    Ok(refusals.into_iter().collect())
}
