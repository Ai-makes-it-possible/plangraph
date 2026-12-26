use super::transfer::{parts, PART_LIMIT};
use super::*;
use std::fs;

/// X12. A selected Keeper is required for both readers and writers even if a local log exists.
#[test]
fn an_unreachable_keeper_never_falls_back_to_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let token = dir.path().join("token");
    fs::write(&token, "fixture-token").unwrap();
    let env = BTreeMap::from([
        ("PG_URL".into(), "http://127.0.0.1:0".into()),
        ("PG_TOKEN_FILE".into(), token.display().to_string()),
    ]);
    let error = read_document(dir.path(), &env).unwrap_err();
    assert!(error.contains("Keeper decision source"), "{error}");
    let error = write(
        dir.path(),
        &env,
        Source::Keeper,
        ["demo", "writer", "decision", "", "decision"],
        || panic!("Keeper operation tried the Git writer"),
        |_| (),
    )
    .unwrap_err();
    assert!(error.contains("Keeper decision source"), "{error}");
}

/// A multipart transfer counts escaped bytes and preserves the last line delimiter.
#[test]
fn parts_preserve_the_original_bytes() {
    let log = format!("{}tail", "\"\\\t☃\n".repeat(300_000));
    let chunks = parts(&log, &digest(log.as_bytes())).unwrap();
    assert!(chunks.len() > 2);
    for chunk in &chunks {
        assert!(serde_json::to_vec(chunk).unwrap().len() <= PART_LIMIT);
        assert!(chunk.part == chunk.parts || chunk.content.ends_with('\n'));
    }
    assert_eq!(
        chunks
            .into_iter()
            .map(|part| part.content)
            .collect::<String>(),
        log
    );
}
