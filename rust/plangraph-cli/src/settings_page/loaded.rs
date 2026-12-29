//! Settings evidence supplied by the readers that apply it.

use super::running::{stamp, Report};
use chrono::{DateTime, Utc};
use pg_worker_core::settings_receipt::{Receipt, MODEL, POLICY, PROFILE, REGISTRY};
use serde_json::Value;
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

/// Read settings only from the matching computer's registry in the private inventory.
pub(super) fn take_inventory(data: &mut Value) -> Vec<Receipt> {
    let loads = data["hosts"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|row| Receipt::from_row(row, &[REGISTRY]))
        .collect();
    strip_inventory(data);
    loads
}

/// Keep receipts out of the public payload even if the installed collector sends them.
pub(crate) fn strip_inventory(data: &mut Value) -> bool {
    match data {
        Value::Object(fields) => {
            let mut changed = fields.remove("settings_loads").is_some();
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

fn stamp_at(at: i64) -> Option<String> {
    DateTime::from_timestamp(at, 0).map(stamp)
}

/// A newer load can withdraw a key, but only a reading of the key can date its last answer.
pub(super) fn answer(
    loads: &[Receipt],
    file: &str,
    key: &[String],
    host: &str,
    now: i64,
    stale_after: i64,
) -> Option<Report> {
    let matches = || {
        loads
            .iter()
            .filter(|load| load.file == file && load.host == host && load.at <= now)
    };
    let latest = matches().max_by_key(|load| load.at)?;
    let (last_answer, value) = matches()
        .filter_map(|load| {
            Some((
                load,
                &load.values.iter().find(|reading| reading.key == key)?.value,
            ))
        })
        .max_by_key(|(load, _)| load.at)?;
    let at = stamp_at(last_answer.at)?;
    if !std::ptr::eq(latest, last_answer) {
        return Some(Err((
            "the service did not report this key".into(),
            Some(at),
        )));
    }
    if latest.stale || now.saturating_sub(latest.at) > stale_after {
        return Some(Err(("the service's last answer is stale".into(), Some(at))));
    }
    Some(Ok((value.clone(), at)))
}

const FEEDER_LOG: &str = ".local/state/plangraph/feeder/events.jsonl";
/// What the scheduled dry tick records; a live tick appends to the log.
const FEEDER_SHADOW: &str = ".local/state/plangraph/feeder/shadow.json";
/// The log grows without bound; the last ticks stand at its end.
const TAIL: u64 = 1 << 18;

/// Whether a row holds the limits its tick ran with.
fn limited(row: &Value) -> bool {
    row["limits"].as_object().is_some_and(|l| !l.is_empty())
}

/// The time of a tick row.
fn ticked(row: &Value) -> Option<DateTime<Utc>> {
    let at = DateTime::parse_from_rfc3339(row["at"].as_str()?).ok()?;
    Some(at.to_utc())
}

/// The recent ticks in the log of the live feeder.
fn logged_ticks(home: &Path) -> Option<Vec<Value>> {
    let mut file = fs::File::open(home.join(FEEDER_LOG)).ok()?;
    let length = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(TAIL)))
        .ok()?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail).ok()?;
    Some(
        String::from_utf8_lossy(&tail)
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(limited)
            .collect(),
    )
}

/// The recent shadow ticks, with their times normalized to the event log format.
fn shadow_ticks(home: &Path) -> Option<Vec<Value>> {
    let samples: Vec<Value> =
        serde_json::from_slice(&fs::read(home.join(FEEDER_SHADOW)).ok()?).ok()?;
    Some(
        samples
            .into_iter()
            .filter(limited)
            .filter_map(|mut row| {
                row["at"] = stamp_at(row["at"].as_i64()?)?.into();
                Some(row)
            })
            .collect(),
    )
}

/// Older ticks can date prior answers. Only the newest tick gives current values.
pub(super) fn feeder(home: &Path) -> (Option<Value>, Vec<Receipt>) {
    let mut ticks: Vec<_> = [logged_ticks(home), shadow_ticks(home)]
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    ticks.sort_by_key(ticked);
    let latest = ticks.pop();
    let receipts = |row: &Value| Receipt::from_row(row, &[POLICY, MODEL, PROFILE]);
    let mut loads: Vec<_> = ticks
        .iter()
        .flat_map(receipts)
        .map(|mut load| {
            load.stale = true;
            load
        })
        .collect();
    loads.extend(latest.iter().flat_map(receipts));
    (latest, loads)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_worker_core::settings_receipt::Reading;
    use serde_json::json;

    #[test]
    fn a_peer_cannot_answer_and_an_omitted_key_keeps_its_own_time() {
        let key = ["hosts", "near", "caps", "mem_floor_mb"].map(str::to_owned);
        let receipt = |host: &str, at, values| Receipt {
            file: REGISTRY.into(),
            host: host.into(),
            at,
            stale: false,
            values,
        };
        let value = || Reading {
            key: key.to_vec(),
            value: "24".into(),
        };
        let loads = vec![
            Receipt {
                stale: true,
                ..receipt("near", 10, vec![value()])
            },
            receipt("near", 20, vec![]),
            receipt("far", 20, vec![value()]),
        ];
        let report = answer(&loads, REGISTRY, &key, "near", 21, 10).unwrap();
        assert_eq!(
            report,
            Err((
                "the service did not report this key".into(),
                Some(stamp_at(10).unwrap())
            ))
        );
        let key = ["hosts", "near", "caps", "max_runs"].map(str::to_owned);
        assert!(answer(&loads, REGISTRY, &key, "near", 21, 10).is_none());
    }

    #[test]
    fn private_inventory_takes_only_its_own_registry_readings() {
        let receipt = |file, host| json!({"file":file,"host":host,"at":1,"values":[]});
        let mut data = json!({"hosts":[{
            "host":"near",
            "settings_loads":[receipt(REGISTRY,"far"),receipt(POLICY,"near"),
                receipt(MODEL,"near"),receipt(PROFILE,"near"),receipt(REGISTRY,"near")]
        }], "extra":{"settings_loads":[receipt(REGISTRY,"near")]}});
        let loads = take_inventory(&mut data);
        assert_eq!(loads.len(), 1);
        assert_eq!(loads[0].host, "near");
        assert!(!data.to_string().contains("settings_loads"));
    }

    #[cfg(unix)]
    #[test]
    fn feeder_receipts_follow_the_installed_timer_and_only_date_reported_keys() {
        use crate::settings_page::{list::List, running::Services};
        use pg_worker_core::settings_receipt::MODEL_KEY;
        use std::{collections::BTreeMap, fs};

        let home = tempfile::tempdir().unwrap();
        let state = home.path().join(".local/state/plangraph/feeder");
        fs::create_dir_all(&state).unwrap();
        let tick = json!({"at":1000, "host":"near","limits":{"batch_max_items":3},
            "settings_loads":[Receipt::new(MODEL, "near", 1000, vec![
                Reading::new(MODEL_KEY, "example-model"),
                Reading::new(["routes", "example", "legs"], "example-route"),
            ])]
        });
        let shadow = state.join("shadow.json");
        fs::write(&shadow, json!([tick]).to_string()).unwrap();
        let manager = |period| {
            pg_worker_core::executable_test_support::write_script(home.path(), "systemctl", &format!(
                "#!/bin/sh\nprintf '%s\\n' 'LoadState=loaded' 'ActiveState=active' 'TimersMonotonic={{ OnBootUSec=2min ; next_elapse=0 }} {{ OnUnitActiveUSec={period} ; next_elapse=0 }}'\n"
            ));
        };
        let env = BTreeMap::from([
            ("HOME".into(), home.path().display().to_string()),
            ("PATH".into(), home.path().display().to_string()),
        ]);
        let list =
            List::parse(include_str!("../../../../configuration/settings-page.toml")).unwrap();
        let source = list
            .source
            .iter()
            .find(|source| source.file == MODEL)
            .unwrap();
        let model = MODEL_KEY.map(str::to_owned);
        let routes = ["routes", "example", "legs"].map(str::to_owned);
        let service = || {
            Services::new(
                &env,
                "near".into(),
                None,
                DateTime::from_timestamp(1900, 0).unwrap(),
                &list,
                Default::default(),
                vec![],
            )
        };
        manager("20min");
        let services = service();
        assert_eq!(
            services.loaded(source, &model).unwrap().0,
            Ok(("example-model".into(), stamp_at(1000).unwrap()))
        );
        assert!(services.loaded(source, &routes).is_none());
        manager("2min");
        let services = service();
        assert_eq!(
            services.loaded(source, &model).unwrap().0.unwrap_err().1,
            stamp_at(1000)
        );
        assert!(services
            .feeder("/limits/unknown", None)
            .unwrap_err()
            .1
            .is_none());
        manager("20min");
        fs::write(
            &shadow,
            json!([tick, {
                "at":1850,"host":"near","limits":{"batch_max_items":3}
            }])
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            service().loaded(source, &model).unwrap().0.unwrap_err().1,
            stamp_at(1000)
        );
    }

    #[test]
    fn settings_reads_lane_cleanup_receipts_only_for_the_publishing_host() {
        use crate::settings_page::{list::List, running::Services};
        use pg_worker_core::settings_receipt::{CLEANUP_RECEIPT, SITE};
        use std::collections::BTreeMap;

        let home = tempfile::tempdir().unwrap();
        let path = home.path().join(CLEANUP_RECEIPT);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let key = ["lane_cleanup", "max_deletes"];
        let receipt = Receipt::new(SITE, "near", 1000, vec![Reading::new(key, 7)]);
        fs::write(path, serde_json::to_vec(&receipt).unwrap()).unwrap();
        let env = BTreeMap::from([("HOME".into(), home.path().display().to_string())]);
        let list =
            List::parse(include_str!("../../../../configuration/settings-page.toml")).unwrap();
        let source = list
            .source
            .iter()
            .find(|source| source.file == SITE)
            .unwrap();
        let service = |host: &str| {
            Services::new(
                &env,
                host.into(),
                None,
                DateTime::from_timestamp(1100, 0).unwrap(),
                &list,
                Default::default(),
                vec![],
            )
        };
        assert_eq!(
            service("near")
                .loaded(source, &key.map(str::to_owned))
                .unwrap()
                .0,
            Ok(("7".into(), stamp_at(1000).unwrap()))
        );
        assert!(service("far")
            .loaded(source, &key.map(str::to_owned))
            .is_none());
    }
}
