//! Persistence for the single waiting pick.

use pg_worker_core::run::{
    chain_record_pick::{Pick, Sealed},
    record::new_run_id,
    record_file::{read_bytes, ReadError, MAX_RECORD_BYTES},
};
use serde_json::{json, Value};
use std::{fs, path::Path};

const WAITING: &str = "waiting-pick";
const INVALID: &str = "pick_store_invalid";
const LIFETIME_SECONDS: i64 = 60 * 60;

/// Read the entire sealed record before using any of its fields.
pub(super) fn read(state: &Path) -> Result<Option<Pick>, &'static str> {
    let bytes = match read_bytes(&state.join(WAITING)) {
        Ok(bytes) => bytes,
        Err(ReadError::Missing) => return Ok(None),
        Err(ReadError::Invalid) => return Err(INVALID),
    };
    let saved: Sealed = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    saved.open().map(Some)
}

/// Expose the selected item and its window without publishing private writer inputs.
pub(super) fn summary(pick: &Pick) -> Value {
    json!({
        "id":pick.id, "items":pick.items.iter().map(|item| &item.key).collect::<Vec<_>>(),
        "wish":pick.wish, "reason":"eligible batch selected by the feeder",
        "made":pick.made, "valid_until":pick.valid_until,
    })
}

/// Return the stored selection only during its sealed validity window.
pub(in crate::feeder) fn waiting(state: &Path, at: i64) -> Result<Value, &'static str> {
    Ok(read(state)?
        .filter(|pick| (pick.made..pick.valid_until).contains(&at))
        .as_ref()
        .map_or(Value::Null, summary))
}

/// Reuse an identical live pick, or publish a complete replacement under the store lock.
pub(super) fn publish(
    state: &Path,
    at: i64,
    build: impl Fn(String, i64, i64) -> Pick,
) -> Result<Value, &'static str> {
    fs::create_dir_all(state).map_err(|_| "pick_store_unavailable")?;
    let path = state.join(WAITING);
    let _lock = crate::atomic::try_lock(&path).map_err(|_| "pick_store_busy")?;
    if let Some(current) = read(state)? {
        if current.made > at
            || ((current.made..current.valid_until).contains(&at)
                && current == build(current.id.clone(), current.made, current.valid_until))
        {
            return Ok(summary(&current));
        }
    }
    let sealed = Sealed::new(build(new_run_id(), at, at.saturating_add(LIFETIME_SECONDS)));
    let bytes = serde_json::to_vec(&sealed).map_err(|_| "pick_store_write_failed")?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err("pick_store_too_large");
    }
    crate::atomic::write(&path, &bytes).map_err(|_| "pick_store_write_failed")?;
    Ok(summary(&sealed.pick))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_worker_core::run::chain_record_pick::{Item, Spec};

    /// Supply each kind of pin that the production store must verify.
    fn pick(id: String, made: i64, valid_until: i64) -> Pick {
        Pick {
            id,
            items: vec![Item {
                key: "demo:AAA-1".into(),
                epoch: 4,
                revision: "revision".into(),
            }],
            spec: Spec {
                path: "docs/specs/AAA-1.md".into(),
                digest: "spec digest".into(),
                commit: "spec commit".into(),
            },
            made,
            valid_until,
            wish: "WISH-WRITER".into(),
            card: json!({
                "run_kind":"native-codex", "writer_cap":1,
                "batch_steps":{"base":"base commit","repo":"demo/project",
                    "origin":"https://example.invalid/demo/project",
                    "origin_urls":{"fetch":["https://example.invalid/demo/project"],
                                   "push":["https://example.invalid/demo/project"]},
                    "writer_cap":1,"ci_class_command":"ci provider","train_join_command":"landing provider"},
            }),
            brief: "writer brief".into(),
        }
    }

    /// Enumerate independent edits of every persisted leaf while preserving its JSON type.
    fn mutations(value: &Value) -> Vec<Value> {
        match value {
            Value::Object(fields) => fields
                .iter()
                .flat_map(|(key, field)| {
                    mutations(field).into_iter().map(move |change| {
                        let mut changed = value.clone();
                        changed[key] = change;
                        changed
                    })
                })
                .collect(),
            Value::Array(fields) => fields
                .iter()
                .enumerate()
                .flat_map(|(index, field)| {
                    mutations(field).into_iter().map(move |change| {
                        let mut changed = value.clone();
                        changed[index] = change;
                        changed
                    })
                })
                .collect(),
            Value::String(text) => vec![json!(format!("{text} changed"))],
            Value::Number(number) => vec![json!(number.as_i64().unwrap() + 1)],
            other => panic!("add a typed mutation for {other}"),
        }
    }

    /// Every individual field edit is rejected by the reader of the real store format.
    #[test]
    fn every_pick_field_is_verified_on_read() {
        let state = tempfile::tempdir().unwrap();
        publish(state.path(), 100, pick).unwrap();
        assert!(read(state.path()).unwrap().is_some());
        let path = state.path().join(WAITING);
        let original: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let variants = mutations(&original);
        assert_eq!(variants.len(), 22);
        for changed in variants {
            fs::write(&path, changed.to_string()).unwrap();
            assert_eq!(
                read(state.path()).unwrap_err(),
                "pick_digest_changed",
                "{changed}"
            );
        }
    }

    /// Keep an identical pick for one window and use a fresh ID after expiration or input drift.
    #[test]
    fn publication_reuses_only_the_same_current_selection() {
        let state = tempfile::tempdir().unwrap();
        let first = publish(state.path(), 100, pick).unwrap();
        assert_eq!(publish(state.path(), 101, pick).unwrap(), first);
        assert_eq!(waiting(state.path(), 3699).unwrap(), first);
        assert_eq!(waiting(state.path(), 3700).unwrap(), Value::Null);
        let next = publish(state.path(), 3700, pick).unwrap();
        assert_ne!(next["id"], first["id"]);
        let changed = publish(state.path(), 3701, |id, made, expires| {
            let mut candidate = pick(id, made, expires);
            candidate.card["batch_steps"]["train_join_command"] = json!("new landing provider");
            candidate
        })
        .unwrap();
        assert_ne!(changed["id"], next["id"]);
    }
}
