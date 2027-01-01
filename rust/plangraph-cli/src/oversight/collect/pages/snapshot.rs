use super::{cursor, reportable, Finding, PAGE_BYTES, PAGE_ROWS};
use crate::oversight::inbox::{private_dirs, Store};
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Seek, SeekFrom, Write};
use std::path::PathBuf;

fn path(store: &Store, role: &str) -> PathBuf {
    store
        .root
        .join("inbox-pages")
        .join(format!("{role}.snapshot"))
}

pub(super) fn cursor_parts(cursor: &str) -> Option<(&str, u64)> {
    let (generation, offset) = cursor.strip_prefix("s:")?.split_once('.')?;
    if generation.len() != 16 || !generation.bytes().all(|ch| ch.is_ascii_hexdigit()) {
        return None;
    }
    Some((generation, offset.parse().ok()?))
}

pub(in crate::oversight) fn first_page(
    store: &Store,
    role: &str,
    rows: Vec<&Finding>,
) -> Result<(String, Option<String>), String> {
    let mut rows: Vec<_> = rows.into_iter().map(|row| (cursor(row), row)).collect();
    rows.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mut encoded = rows.into_iter().map(|(_, row)| encode(row));
    let (page, carry) = page(|| encoded.next().transpose()).map_err(|e| e.to_string())?;
    let Some(carry) = carry else {
        return Ok((page, None));
    };

    // One immutable spool per role. A competing first page can replace it, at
    // which point the earlier reader rejects the new generation.
    let path = path(store, role);
    let dir = path.parent().ok_or("missing inbox snapshot directory")?;
    private_dirs(dir)?;
    crate::atomic::regular(&path).map_err(|e| e.to_string())?;
    let mut nonce = [0; 8];
    getrandom::fill(&mut nonce).map_err(|e| e.to_string())?;
    let generation = format!("{:016x}", u64::from_ne_bytes(nonce));
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    let offset = generation.len() + 1;
    {
        let mut writer = BufWriter::new(temp.as_file_mut());
        writeln!(writer, "{generation}").map_err(|e| e.to_string())?;
        writeln!(writer, "{carry}").map_err(|e| e.to_string())?;
        for row in encoded {
            writeln!(writer, "{}", row.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        }
        writer.flush().map_err(|e| e.to_string())?;
    }
    temp.persist(path).map_err(|e| e.error.to_string())?;
    Ok((page, Some(format!("s:{generation}.{offset}"))))
}

pub(in crate::oversight) fn next_page(
    store: &Store,
    role: &str,
    after: &str,
) -> Result<(String, Option<String>), String> {
    let (generation, offset) = cursor_parts(after).ok_or("invalid inbox snapshot cursor")?;
    let path = path(store, role);
    crate::atomic::regular(&path).map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(File::open(path).map_err(|e| e.to_string())?);
    let mut header = String::new();
    reader.read_line(&mut header).map_err(|e| e.to_string())?;
    if header.trim_end() != generation
        || offset < header.len() as u64
        || offset
            >= reader
                .get_ref()
                .metadata()
                .map_err(|e| e.to_string())?
                .len()
    {
        return Err("the inbox snapshot is no longer available".into());
    }
    reader
        .seek(SeekFrom::Start(offset))
        .map_err(|e| e.to_string())?;
    let (page, carry) = page(|| {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        line.pop(); // All snapshot rows are newline-terminated JSON.
        Ok(Some(line))
    })
    .map_err(|e| e.to_string())?;
    let next = if let Some(row) = carry {
        let end = reader.stream_position().map_err(|e| e.to_string())?;
        Some(format!("s:{generation}.{}", end - row.len() as u64 - 1))
    } else {
        None
    };
    Ok((page, next))
}

fn encode(row: &Finding) -> io::Result<String> {
    if reportable(row) {
        serde_json::to_string(row)
    } else {
        let mut terminal = row.clone();
        terminal.evidence = serde_json::Value::Null;
        terminal.summary.clear();
        terminal.suggest.clear();
        serde_json::to_string(&terminal)
    }
    .map_err(io::Error::other)
}

/// Preserve the earlier cursor protocol for collectors still on the previous release.
pub(in crate::oversight) fn legacy_page(
    rows: Vec<&Finding>,
    after: &str,
) -> Result<(String, Option<String>), String> {
    let mut rows: Vec<_> = rows.into_iter().map(|row| (cursor(row), row)).collect();
    rows.retain(|(key, _)| key.as_str() > after);
    rows.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mut last = None;
    let mut pending = None;
    let mut rows = rows.into_iter();
    let (body, carry) = page(|| {
        let Some((key, row)) = rows.next() else {
            return Ok(None);
        };
        last = pending.replace(key);
        encode(row).map(Some)
    })
    .map_err(|e| e.to_string())?;
    Ok((body, carry.and(last)))
}

fn page(
    mut next: impl FnMut() -> io::Result<Option<String>>,
) -> io::Result<(String, Option<String>)> {
    let mut body = String::from("[");
    for index in 0..=PAGE_ROWS {
        let Some(row) = next()? else {
            break;
        };
        if index == PAGE_ROWS || (index > 0 && body.len() + row.len() + 2 > PAGE_BYTES) {
            body.push(']');
            return Ok((body, Some(row)));
        }
        if index > 0 {
            body.push(',');
        }
        body.push_str(&row);
    }
    body.push(']');
    Ok((body, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oversight::clock::timestamp;
    use crate::oversight::finding::{Ack, State};
    use crate::oversight::inbox_tests::cause_finding;

    #[test]
    fn continuation_uses_the_original_snapshot_and_rejects_a_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::new(temp.path());
        let mut rows: Vec<_> = (0..=PAGE_ROWS)
            .map(|number| {
                let id = format!("fixture-{number:03}");
                let mut row = cause_finding("fixture", &id, 100, 1, &["overseer"]);
                row.id = id;
                row
            })
            .collect();
        rows[0].state = State::Cleared;
        rows[0].ack = Some(Ack {
            by: "overseer".into(),
            at: timestamp(100),
            item: "fixture:FIX".into(),
            lesson: None,
            fix_commit: Some("0123456789abcdef0123456789abcdef01234567".into()),
        });
        let (first, after) = first_page(&store, "overseer", rows.iter().collect()).unwrap();
        assert_eq!(
            serde_json::from_str::<Vec<Finding>>(&first).unwrap().len(),
            PAGE_ROWS
        );
        assert!(!first.contains("\"id\":\"fixture-000\""));
        let after = after.unwrap();
        // The live inbox can change independently while the old snapshot is read.
        rows[0].state = State::Open;
        rows[0].reopened = 1;
        rows[0].ack = None;
        let (second, next) = next_page(&store, "overseer", &after).unwrap();
        let second: Vec<Finding> = serde_json::from_str(&second).unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].id, "fixture-000");
        assert_eq!(second[0].state, State::Cleared);
        assert_eq!(second[0].reopened, 0);
        assert!(next.is_none());
        let (replacement, _) = first_page(&store, "overseer", rows.iter().collect()).unwrap();
        assert!(replacement.contains("\"id\":\"fixture-000\""));
        assert!(next_page(&store, "overseer", &after).is_err());
    }
}
