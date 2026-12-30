//! Persistence for the single waiting pick.

use chrono::{DateTime, Utc};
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
fn read(state: &Path) -> Result<Option<Sealed>, &'static str> {
    let bytes = match read_bytes(&state.join(WAITING)) {
        Ok(bytes) => bytes,
        Err(ReadError::Missing) => return Ok(None),
        Err(ReadError::Invalid) => return Err(INVALID),
    };
    let saved: Sealed = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    saved.open().map(Some)
}

/// Expose the selected item and its window without publishing private writer inputs.
fn summary(pick: &Pick) -> Value {
    json!({
        "id":pick.id, "items":pick.items.iter().map(|item| &item.key).collect::<Vec<_>>(),
        "wish":pick.wish, "reason":pick.card["batch_reason"].as_str().unwrap_or("eligible batch selected by the feeder"),
        "made":pick.made, "valid_until":pick.valid_until,
    })
}

pub(in crate::feeder) struct Waiting {
    pub pick: Value,
    pub reason: Option<String>,
}

impl Waiting {
    /// Expose either the eligible pick or the reason it is held or withdrawn.
    fn report(record: Option<&Sealed>, at: i64, off: bool) -> Self {
        let current = record.and_then(|row| row.pick.as_ref());
        let current_format =
            |pick: &Pick| pick.card["batch_steps"]["trial_format"] == super::TRIAL_FORMAT;
        let reason = if off {
            Some("kill_switch".into())
        } else if current.is_some_and(|pick| !current_format(pick)) {
            Some("pick_reselection_required".into())
        } else {
            record.and_then(|row| row.reason.clone())
        };
        let pick = current
            .filter(|pick| {
                !off && current_format(pick) && (pick.made..pick.valid_until).contains(&at)
            })
            .map_or(Value::Null, summary);
        Self { pick, reason }
    }

    /// Copy the shared readback fields to a tick without altering its ordinary result.
    pub(in crate::feeder) fn show(self, row: &mut Value) {
        row["waiting_pick"] = self.pick;
        if let Some(reason) = self.reason {
            row["trial_reason"] = json!(reason);
        }
    }
}

/// Read the waiting pick or its withdrawal, honoring the current stop file.
pub(in crate::feeder) fn waiting(
    home: &Path,
    state: &Path,
    at: i64,
) -> Result<Waiting, &'static str> {
    Ok(Waiting::report(
        read(state)?.as_ref(),
        at,
        pg_worker_core::host_launch::feeder_off(home),
    ))
}

/// Publish the latest observation under the store lock, retaining identical picks in their window.
pub(super) fn publish(
    state: &Path,
    observed: DateTime<Utc>,
    clock: impl FnOnce() -> i64,
    selection: Result<impl Fn(String, i64, i64) -> Pick, &str>,
    controls: impl Fn() -> Result<bool, &'static str>,
) -> Result<Waiting, &'static str> {
    fs::create_dir_all(state).map_err(|_| "pick_store_unavailable")?;
    let path = state.join(WAITING);
    let _lock = crate::atomic::try_lock(&path).map_err(|_| "pick_store_busy")?;
    let saved = read(state)?;
    let at = clock();
    let current = saved.as_ref().and_then(|record| record.pick.as_ref());
    let off = match controls() {
        Ok(off) => off,
        Err(reason) => {
            return Ok(Waiting {
                pick: Value::Null,
                reason: Some(reason.into()),
            })
        }
    };
    if saved
        .as_ref()
        .and_then(|record| record.observed)
        .is_some_and(|old| old >= observed)
        || current.is_some_and(|pick| pick.made > at)
    {
        return Ok(Waiting::report(saved.as_ref(), at, off));
    }
    let candidate = selection.map(|build| {
        if let Some(pick) = current.filter(|pick| (pick.made..pick.valid_until).contains(&at)) {
            let same = build(pick.id.clone(), pick.made, pick.valid_until);
            if *pick == same {
                return same;
            }
        }
        build(new_run_id(), at, at.saturating_add(LIFETIME_SECONDS))
    });
    let mut sealed = Sealed::new(observed, if off { Err("kill_switch") } else { candidate });
    loop {
        let bytes = serde_json::to_vec(&sealed).map_err(|_| "pick_store_write_failed")?;
        if bytes.len() as u64 > MAX_RECORD_BYTES {
            return Err("pick_store_too_large");
        }
        let mut held = None;
        let result = crate::atomic::write_checked(&path, &bytes, || {
            held = match controls() {
                Ok(true) if sealed.reason.as_deref() != Some("kill_switch") => Some("kill_switch"),
                Ok(_) => None,
                Err(reason) => Some(reason),
            };
            held.map_or(Ok(()), |reason| Err(std::io::Error::other(reason)))
        });
        match held {
            Some("kill_switch") => sealed = Sealed::new(observed, Err("kill_switch")),
            Some(reason) => {
                return Ok(Waiting {
                    pick: Value::Null,
                    reason: Some(reason.into()),
                })
            }
            None => {
                result.map_err(|_| "pick_store_write_failed")?;
                return Ok(Waiting::report(Some(&sealed), at, false));
            }
        }
    }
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
                "run_kind":"native-codex", "writer_cap":1, "batch_reason":"no-related-ready-item",
                "item_keys":["demo:AAA-1"],
                "batch_steps":{"base":"base commit","repo":"demo/project",
                    "origin":"https://example.invalid/demo/project",
                    "origin_urls":{"fetch":["https://example.invalid/demo/project"],
                                   "push":["https://example.invalid/demo/project"]},
                    "writer_cap":1,"trial_format":super::super::TRIAL_FORMAT},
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
            Value::String(text) => vec![DateTime::parse_from_rfc3339(text).map_or_else(
                |_| json!(format!("{text} changed")),
                |time| json!(time + chrono::Duration::nanoseconds(1)),
            )],
            Value::Number(number) => vec![json!(number.as_i64().unwrap() + 1)],
            Value::Null => vec![json!("changed")],
            other => panic!("add a typed mutation for {other}"),
        }
    }

    /// Every individual field edit is rejected by the reader of the real store format.
    #[test]
    fn every_pick_field_is_verified_on_read() {
        let state = tempfile::tempdir().unwrap();
        publish(state.path(), stamp(100, 0), || 100, Ok(pick), || Ok(false)).unwrap();
        assert!(read(state.path()).unwrap().is_some());
        let path = state.path().join(WAITING);
        let original: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let variants = mutations(&original);
        assert_eq!(variants.len(), 25);
        for changed in variants {
            fs::write(&path, changed.to_string()).unwrap();
            assert_eq!(
                read(state.path()).unwrap_err(),
                "pick_digest_changed",
                "{changed}"
            );
        }
    }

    /// Use two observations within a single wall-clock second.
    fn stamp(at: i64, nanos: u32) -> DateTime<Utc> {
        DateTime::from_timestamp(at, nanos).unwrap()
    }

    /// Keep an identical pick for one window and fence delayed publications even after withdrawal.
    #[test]
    fn publication_reuses_only_the_same_current_selection() {
        let state = tempfile::tempdir().unwrap();
        let publish_at = |at, nanos, build| {
            publish(state.path(), stamp(at, nanos), || at, build, || Ok(false)).unwrap()
        };
        let first = publish_at(100, 0, Ok(pick as fn(_, _, _) -> _)).pick;
        assert_eq!(publish_at(101, 3, Ok(pick)).pick, first);
        assert_eq!(
            waiting(state.path(), state.path(), 3699).unwrap().pick,
            first
        );
        assert_eq!(
            waiting(state.path(), state.path(), 3700).unwrap().pick,
            Value::Null
        );
        let next = publish_at(3700, 0, Ok(pick)).pick;
        assert_ne!(next["id"], first["id"]);
        let change = |id, made, expires| {
            let mut candidate = pick(id, made, expires);
            candidate.card["batch_steps"]["origin"] = json!("git@example.invalid:demo/project");
            candidate
        };
        let changed = publish_at(3701, 2, Ok(change)).pick;
        assert_ne!(changed["id"], next["id"]);
        assert_eq!(publish_at(3701, 1, Ok(pick)).pick, changed);
        assert_eq!(
            publish_at(3701, 3, Err("idle")).reason.as_deref(),
            Some("idle")
        );
        let delayed = publish_at(3701, 1, Ok(pick));
        assert_eq!(delayed.pick, Value::Null);
        assert_eq!(delayed.reason.as_deref(), Some("idle"));
    }

    /// Stop and setting changes after staging prevent replacement with a pick.
    #[test]
    fn controls_are_rechecked_at_replacement() {
        for revoked in [false, true] {
            let state = tempfile::tempdir().unwrap();
            let checked = std::cell::Cell::new(false);
            let report = publish(
                state.path(),
                stamp(100, 0),
                || 100,
                Ok(pick),
                || {
                    if !checked.replace(true) {
                        Ok(false)
                    } else if revoked {
                        Err("no_setting")
                    } else {
                        Ok(true)
                    }
                },
            )
            .unwrap();
            assert!(report.pick.is_null());
            assert_eq!(
                report.reason.as_deref(),
                Some(if revoked { "no_setting" } else { "kill_switch" })
            );
            assert_eq!(read(state.path()).unwrap().is_none(), revoked);
        }
    }
}
