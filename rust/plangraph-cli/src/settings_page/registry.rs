//! Computer registry readings from the private inventory.
use super::running::stamp;
use chrono::{DateTime, Utc};
use pg_worker_core::{
    hosts::HostRegistry,
    settings_receipt::{inventory, registry_host, AnswerOrder, FIELD},
};
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) struct Registry {
    answers: BTreeMap<Vec<String>, (u64, AnswerOrder)>,
    now: i64,
    stale_after: i64,
    pub(super) validated: bool,
}

impl Registry {
    /// Read the latest valid answer for each key, including keys resolved through aliases.
    pub(super) fn read(
        bytes: Option<&[u8]>,
        now: DateTime<Utc>,
        stale_after: i64,
        admission: Option<&HostRegistry>,
    ) -> Self {
        let now = now.timestamp();
        let mut answers = BTreeMap::new();
        if let Some(data) = bytes.and_then(|bytes| serde_json::from_slice(bytes).ok()) {
            let loads = inventory(&data, now).filter_map(|load| match admission {
                Some(registry) => load.resolved(registry),
                None => Some(load),
            });
            for load in loads {
                let order = load.answer_order();
                for reading in load.values {
                    let answer = answers.entry(reading.key).or_insert((0, (None, 0, false)));
                    if order >= answer.1 {
                        *answer = (reading.value, order);
                    }
                }
            }
        }
        Self {
            answers,
            now,
            stale_after,
            validated: admission.is_some(),
        }
    }

    pub(super) fn keys(&self) -> impl Iterator<Item = &[String]> {
        self.answers.keys().map(Vec::as_slice)
    }

    /// The computer, time, and the reading if it is still fresh.
    pub(super) fn answer<'a>(
        &self,
        file: &str,
        key: &'a [String],
    ) -> Option<(&'a str, String, Option<u64>)> {
        let host = registry_host(file, key)?;
        let &(value, (_, at, fresh)) = self.answers.get(key)?;
        let time = stamp(DateTime::from_timestamp(at, 0)?);
        let fresh = fresh && self.now - at <= self.stale_after;
        Some((host, time, fresh.then_some(value)))
    }
}

/// Keep receipt fields out of the public payload even if an installed collector returns them.
pub(crate) fn strip_inventory(data: &mut Value) -> bool {
    match data {
        Value::Object(fields) => {
            let mut changed = fields.remove(FIELD).is_some();
            for value in fields.values_mut() {
                changed |= strip_inventory(value);
            }
            changed
        }
        Value::Array(rows) => {
            let mut changed = false;
            for row in rows {
                changed |= strip_inventory(row);
            }
            changed
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_page::tests::{now, row, Fixture};
    use pg_worker_core::settings_receipt::{history as receipt_history, Receipt, REGISTRY};
    use serde_json::json;

    const LIST: &str = r#"
schema = 1
[[source]]
file = "hosts.json"
format = "json"
installed = ".config/plangraph/hosts.json"
hosts = "{1}"
projects = "all"
setting = [
    { key = "hosts.*.caps.mem_floor_mb", subject = "Limits", name = "Memory on {1}" },
    { key = "hosts.*.caps.max_runs", subject = "Limits", name = "Runs on {1}" },
]
"#;

    fn history(
        previous: impl IntoIterator<Item = Receipt>,
        current: impl IntoIterator<Item = Receipt>,
    ) -> BTreeMap<String, Vec<Receipt>> {
        let collected = now().timestamp();
        receipt_history(previous, current, collected, collected)
    }

    fn host(id: &str, aliases: &[&str], caps: Value) -> Value {
        let mut entry = json!({"id":id,"aliases":aliases,"transport":"local","os":"linux",
            "state_dir":"/var/empty","caps":{"max_runs":1,"max_writers":1,
                "max_seats":1,"max_sessions":1,"mem_floor_mb":800},
            "warmup":{"warmup_s":1,"ramp_mb":{}},"session_mb":128,
            "roles":["implement"],"repos":{}});
        for (name, value) in caps.as_object().unwrap() {
            entry["caps"][name] = value.clone();
        }
        entry
    }

    fn configured(hosts: &[Value]) -> String {
        json!({"version":1,"self":"near","hosts":hosts}).to_string()
    }

    fn load(host: &str, caps: Value, seconds_ago: i64) -> Receipt {
        let values = caps
            .as_object()
            .unwrap()
            .iter()
            .map(|(cap, value)| json!({"key":["hosts",host,"caps",cap],"value":value}))
            .collect::<Vec<_>>();
        test_receipt(host, seconds_ago, &values)
    }

    fn test_receipt(host: &str, seconds_ago: i64, values: &[Value]) -> Receipt {
        let encoded = json!({"source":"writer_placement_v1","file":REGISTRY,"host":host,
            "at":now().timestamp() - seconds_ago,"values":values});
        Receipt::decode(&encoded, host, now().timestamp()).unwrap()
    }

    #[test]
    fn a_peer_cannot_answer_and_an_omitted_key_keeps_its_own_time() {
        let mut fixture = Fixture::new(LIST);
        let path = ".config/plangraph/hosts.json";
        fixture.home(
            path,
            &configured(&[host("near", &[], json!({"mem_floor_mb":800}))]),
        );
        let before = load("near", json!({"mem_floor_mb":800}), 30);
        let id = "hosts.json#hosts.near.caps.mem_floor_mb";
        fixture.agents = Some(
            json!({FIELD:history([], [before.clone()])})
                .to_string()
                .into_bytes(),
        );
        let first = fixture.document();
        assert_eq!(row(&first, id)["in_force"], "yes");

        fixture.home(path, r#"{"hosts":[]}"#);
        let current = [
            load("near", json!({"max_runs":8}), 10),
            load("far", json!({"mem_floor_mb":900}), 5),
        ];
        fixture.agents = Some(
            json!({FIELD:history([before], current)})
                .to_string()
                .into_bytes(),
        );
        let document = fixture.document();
        let silent = row(&document, id);
        assert_eq!(silent["in_force"], "unknown");
        assert!(silent["value"].is_null() && silent["running"].is_null());
        assert_eq!(silent["answered_at"], row(&first, id)["answered_at"]);
        assert_eq!(
            row(&document, "hosts.json#hosts.far.caps.mem_floor_mb")["running"],
            "900"
        );
        assert_eq!(
            row(&document, "hosts.json#hosts.near.caps.max_runs")["running"],
            "8"
        );
        assert_eq!(
            row(&document, "hosts.json#hosts.near.caps.max_runs")["in_force"],
            "unknown"
        );

        fixture.home(path, "{");
        let unreadable = fixture.document();
        let unavailable = row(&unreadable, id);
        assert_eq!(unavailable["reason"], "the file could not be read");
        let mut expected = silent.clone();
        expected["reason"] = unavailable["reason"].clone();
        assert_eq!(unavailable, &expected);
        let runs = "hosts.json#hosts.near.caps.max_runs";
        assert_eq!(row(&unreadable, runs)["in_force"], "unknown");
        assert_eq!(
            row(&unreadable, runs)["answered_at"],
            row(&document, runs)["answered_at"]
        );
        assert_eq!(unreadable["faults"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn comparison_requires_two_unsigned_numbers() {
        let mut fixture = Fixture::new(LIST);
        let report = load("near", json!({"mem_floor_mb":1024}), 30);
        fixture.agents = Some(
            json!({FIELD:history([], [report])})
                .to_string()
                .into_bytes(),
        );
        for (value, status) in [
            (json!(1024), "yes"),
            (json!(1025), "no"),
            (json!("1024"), "unknown"),
            (json!(1024.0), "unknown"),
            (json!([1024]), "unknown"),
            (json!(-1), "unknown"),
            (Value::Null, "unknown"),
        ] {
            fixture.home(
                ".config/plangraph/hosts.json",
                &configured(&[host("near", &[], json!({"mem_floor_mb":value}))]),
            );
            let document = fixture.document();
            let limit = row(&document, "hosts.json#hosts.near.caps.mem_floor_mb");
            assert_eq!(limit["in_force"], status, "{value}");
            assert_eq!(limit["running"], "1024");
            assert!(limit["answered_at"].is_string());
            assert_eq!(limit["registry"], true);
        }
    }

    #[test]
    fn prior_registry_row_and_answer_survive_unavailable_sources() {
        let mut fixture = Fixture::new(LIST);
        let path = ".config/plangraph/hosts.json";
        let file = r#"{"hosts":[{"id":"near","caps":{"mem_floor_mb":800}}]}"#;
        fixture.home(path, file);
        let report = load("near", json!({"mem_floor_mb":800}), 30);
        fixture.agents = Some(
            json!({FIELD:history([], [report])})
                .to_string()
                .into_bytes(),
        );
        let before = fixture.document();
        let id = "hosts.json#hosts.near.caps.mem_floor_mb";
        fixture.previous = Some(before.to_string().into_bytes());
        for inventory in [None, Some(b"{".to_vec())] {
            fixture.agents = inventory;
            for configured in [file, "{}", "{"] {
                fixture.home(path, configured);
                let document = fixture.document();
                let limit = row(&document, id);
                assert_eq!(limit["answered_at"], row(&before, id)["answered_at"]);
                assert_eq!(limit["in_force"], "unknown");
                assert!(limit["running"].is_null());
            }
        }
    }

    #[test]
    fn prior_settings_follow_a_registry_rename() {
        let mut fixture = Fixture::new(LIST);
        let path = ".config/plangraph/hosts.json";
        let before = load("former", json!({"mem_floor_mb":800}), 30);
        fixture.agents = Some(
            json!({FIELD:history([], [before])})
                .to_string()
                .into_bytes(),
        );
        let earlier = fixture.document();
        fixture.previous = Some(earlier.to_string().into_bytes());
        fixture.home(
            path,
            &configured(&[host("near", &["former"], json!({"mem_floor_mb":800}))]),
        );
        let old_id = "hosts.json#hosts.former.caps.mem_floor_mb";
        let new_id = "hosts.json#hosts.near.caps.mem_floor_mb";
        let renamed = fixture.document();
        assert!(!renamed.to_string().contains(old_id));
        assert_eq!(row(&renamed, new_id)["in_force"], "yes");
        let current = load("near", json!({"mem_floor_mb":800}), 10);
        fixture.agents = Some(
            json!({FIELD:history([], [current])})
                .to_string()
                .into_bytes(),
        );
        let refreshed = fixture.document();
        assert!(!refreshed.to_string().contains(old_id));
        assert_eq!(row(&refreshed, new_id)["in_force"], "yes");

        fixture.agents = None;
        let unavailable = fixture.document();
        assert!(!unavailable.to_string().contains(old_id));
        assert_eq!(
            row(&unavailable, new_id)["answered_at"],
            row(&earlier, old_id)["answered_at"]
        );
    }

    #[test]
    fn masked_rows_keep_their_own_time_after_the_file_order_changes() {
        let mut fixture = Fixture::new(LIST);
        fixture.home(".config/plangraph/scrub-words.txt", "near\nfar\n");
        let path = ".config/plangraph/hosts.json";
        let write_registry = |fixture: &Fixture, hosts: [&str; 2]| {
            fixture.home(
                path,
                &json!({"hosts":hosts.map(|id| json!({"id":id,"caps":{"mem_floor_mb":700}}))})
                    .to_string(),
            );
        };
        write_registry(&fixture, ["near", "far"]);
        let first = [
            load("near", json!({"mem_floor_mb":701}), 12),
            load("far", json!({"mem_floor_mb":702}), 34),
        ];
        fixture.agents = Some(
            json!({FIELD:history([], first.clone())})
                .to_string()
                .into_bytes(),
        );
        let before = fixture.document();
        fixture.previous = Some(before.to_string().into_bytes());

        write_registry(&fixture, ["far", "near"]);
        fixture.agents = Some(json!({FIELD:history(first, [])}).to_string().into_bytes());
        let after = fixture.document();
        let id = "hosts.json#hosts.[redacted].caps.mem_floor_mb";
        let second = format!("{id} (2)");
        assert_eq!(row(&before, id)["running"], "701");
        assert_eq!(
            row(&after, id)["answered_at"],
            row(&before, &second)["answered_at"]
        );
        assert_eq!(
            row(&after, &second)["answered_at"],
            row(&before, id)["answered_at"]
        );
        assert!(row(&after, id)["running"].is_null());
        assert!(!after.to_string().contains("near") && !after.to_string().contains("far"));

        fixture.agents = None;
        assert!(row(&fixture.document(), id)["answered_at"].is_null());
    }

    #[test]
    fn private_inventory_takes_only_its_own_registry_readings() {
        let near = load("near", json!({"mem_floor_mb":800}), 30);
        let far = load("far", json!({"mem_floor_mb":900}), 20);
        let mut wrong = json!(near);
        wrong["file"] = "deploy/feeder/policy.toml".into();
        let mut invalid = json!(near);
        invalid["values"][0]["value"] = json!("private text");
        let mut data = json!({FIELD:{"near":[far, wrong, invalid, near]},
                "extra":{FIELD:{"far":[far]}}});
        let receipts: Vec<_> = inventory(&data, now().timestamp()).collect();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].host, "near");
        assert!(strip_inventory(&mut data));
        assert!(!data.to_string().contains(FIELD));
    }

    mod recovery;
}
