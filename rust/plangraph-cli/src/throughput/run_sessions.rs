//! Read harness summaries already transported by agents-view and suppress native duplicates.
use super::{runs::Inputs, Env};
use pg_worker_core::resource_history::harness::{self, Session};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::OpenOptions,
    io::Read,
    path::Path,
};

const MAX_INVENTORY: u64 = 8 * 1024 * 1024;

pub(super) struct Sessions {
    pub rows: Vec<(String, Session)>,
    pub incomplete: bool,
    pub joined: BTreeMap<String, Session>,
}

impl Inputs {
    /// A session known to a non-mirrored native run belongs to that run's usage history.
    pub(super) fn sessions(&self, home: &Path) -> Result<Sessions, String> {
        let known: BTreeSet<_> = self
            .records
            .values()
            .filter(|run| {
                run["run_kind"] == "native-codex"
                    && run["role"].as_str().is_none_or(harness::writer_role)
                    && !pg_worker_core::run::review_signal::is_origin_copy(run)
            })
            .flat_map(|run| {
                ["session_id", "sessionId", "run_id"]
                    .into_iter()
                    .filter_map(|key| run[key].as_str().map(harness::session_tag))
            })
            .collect();
        read(home, &known)
    }
}

/// Load the same collector inventory in manual collection and in the installed tick.
pub(super) fn home(env: &Env) -> Option<&Path> {
    env.get("HOME")
        .filter(|value| !value.is_empty())
        .map(Path::new)
}

/// Admit one copy of each session across host entries, choosing its most recent observation.
fn read(home: &Path, known: &BTreeSet<String>) -> Result<Sessions, String> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options
        .open(home.join(harness::INVENTORY))
        .map_err(|err| err.kind().to_string())?;
    if !file
        .metadata()
        .map_err(|err| err.kind().to_string())?
        .is_file()
    {
        return Err("not a regular inventory".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_INVENTORY + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| err.kind().to_string())?;
    if bytes.len() as u64 > MAX_INVENTORY {
        return Err("inventory exceeds its read limit".into());
    }
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| "inventory is invalid")?;
    let hosts = value["hosts"].as_array().ok_or("inventory has no hosts")?;
    let mut distinct: BTreeMap<String, (String, Session)> = BTreeMap::new();
    let mut incomplete = hosts.is_empty();
    for host in hosts {
        let source = &host["harness_sessions"];
        let Some((name, rows)) = host["host"].as_str().zip(source["records"].as_array()) else {
            incomplete = true;
            continue;
        };
        incomplete |=
            source["complete"] != true || host["stale"] == true || host["readable"] != true;
        for value in rows {
            let Some(row) = harness::project(value) else {
                incomplete = true;
                continue;
            };
            let entry = distinct
                .entry(row.id.clone())
                .or_insert_with(|| (name.to_owned(), row.clone()));
            if row.last > entry.1.last {
                *entry = (name.to_owned(), row);
            }
        }
    }
    let mut rows = Vec::new();
    let mut joined = BTreeMap::new();
    for (id, (host, row)) in distinct {
        if known.contains(&id) {
            joined.insert(id, row);
        } else {
            rows.push((host, row));
        }
    }
    Ok(Sessions {
        rows,
        joined,
        incomplete,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A mirrored observation and a spawner record sharing the harness id contribute once.
    #[test]
    fn telemetry_sessions_deduplicate_native_and_remote_records() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(harness::INVENTORY);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let id = harness::session_tag("fixture session");
        let other = harness::session_tag("different fixture session");
        let summaries = |host| {
            json!({"host":host,"readable":true,"harness_sessions":{"complete":true,"records":[
                {"id":id,"started":1,"last":2},
                {"id":other,"started":2,"last":3,"role":"review"}
            ]}})
        };
        std::fs::write(
            file,
            json!({"hosts":[summaries("one"),summaries("two")]}).to_string(),
        )
        .unwrap();
        let mut input = Inputs::default();
        input.records.insert(
            "run".into(),
            json!({"run_kind":"native-codex","session_id":"fixture session"}),
        );
        input.records.insert("review".into(),
            json!({"run_kind":"fleet-session","role":"review","session_id":"different fixture session"}));
        let sessions = input.sessions(home.path()).unwrap();
        assert_eq!(sessions.rows.len(), 1);
        assert_eq!(sessions.rows[0].1.id, other);
        assert_eq!(sessions.rows[0].1.role.as_deref(), Some("review"));
        assert_eq!(sessions.joined.len(), 1);
        assert_eq!(sessions.joined[&id].last, Some(2));
        assert!(!sessions.incomplete);
    }

    /// The native accepted part keeps its ledger value and fills missing usage from its joined session.
    #[test]
    fn telemetry_accepted_part_uses_one_joined_token_measurement() {
        let mut input = Inputs::default();
        let mut run = json!({"run_kind":"native-codex","session_id":"fixture session",
            "final_head":"reviewed","review":{"head":"reviewed","verdict":"ACCEPT","accepted_at":10},
            "throughput_attempts":[{"model":"gpt-fixture","tokens":30}]
        });
        input.records.insert("run".into(), run.clone());
        input.joined_usage.insert(
            harness::session_tag("fixture session"),
            Session {
                model: Some("gpt-fixture".into()),
                tokens: Some(harness::Tokens {
                    total: 42,
                    ..harness::Tokens::default()
                }),
                ..Session::default()
            },
        );
        let arrival = super::super::Arrival {
            sha: "landed".into(),
            at: 100,
            commits: 1,
            members: vec![("reviewed".into(), vec![])],
            items: vec![],
            parts: None,
            part_heads: None,
        };
        let parts = input.accepted_parts(&arrival);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].1.tokens, Some(30));
        run.as_object_mut().unwrap().remove("throughput_attempts");
        input.records.insert("run".into(), run);
        let parts = input.accepted_parts(&arrival);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].1.tokens, Some(42));
    }
}
