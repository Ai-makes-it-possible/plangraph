//! Project the private resource store through the already masked inventory.

use pg_worker_core::resource_history::{self, Frame, DAY, FILE, SLOT};
use serde_json::{json, Value};
use std::{collections::BTreeMap, io, path::Path};

pub(super) const PUBLIC_LIMIT: usize = 300_000;

/// Read history from the collector's account and distinguish an absent store from a failure.
pub(super) fn read(home: Option<&str>) -> Result<Vec<Frame>, &'static str> {
    let home = home
        .filter(|home| !home.is_empty())
        .ok_or("Collector account unavailable.")?;
    let path = Path::new(home).join(".local/state/plangraph").join(FILE);
    resource_history::read(&path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => crate::throughput::page::COLLECTOR_INACTIVE,
        _ => "The resource history store could not be read.",
    })
}

/// Only uniquely named published computers are eligible to join to old observations.
pub(super) fn hosts(inventory: &Value) -> impl Iterator<Item = (usize, &str, &Value)> {
    let rows = inventory["hosts"].as_array().map_or(&[][..], Vec::as_slice);
    rows.iter().enumerate().filter_map(move |(index, host)| {
        let name = host["host"].as_str().filter(|name| {
            !name.is_empty()
                && !name.contains(pg_worker_core::private_words::MASK)
                && name.parse::<std::net::IpAddr>().is_err()
                && name.parse::<std::net::SocketAddr>().is_err()
        })?;
        (rows.iter().filter(|row| row["host"] == name).count() == 1).then_some((index, name, host))
    })
}

/// Only uniquely named disks on the published computer are eligible to join.
pub(super) fn disks(host: &Value) -> impl Iterator<Item = (usize, &str)> {
    let rows = host["disks"].as_array().map_or(&[][..], Vec::as_slice);
    rows.iter().enumerate().filter_map(move |(index, disk)| {
        let name = disk["name"]
            .as_str()
            .filter(|name| !name.contains("[redacted]"))?;
        (rows.iter().filter(|row| row["name"] == name).count() == 1).then_some((index, name))
    })
}

/// Publish one latest observation per five-minute slot, with an explicit null when it is absent.
pub(super) fn project(frames: &[Frame], inventory: &Value, now: i64) -> Value {
    let end = now.div_euclid(SLOT) * SLOT;
    let start = end - DAY + SLOT;
    let mut slots = BTreeMap::new();
    for frame in frames
        .iter()
        .filter(|frame| (start..=now).contains(&frame.at))
    {
        let slot = frame.at.div_euclid(SLOT) * SLOT;
        let recent: &mut &Frame = slots.entry(slot).or_insert(frame);
        if frame.at >= recent.at {
            *recent = frame;
        }
    }
    let mut history = Vec::new();
    for (index, name, row) in hosts(inventory) {
        let samples: Vec<_> = (start..=end)
            .step_by(SLOT as usize)
            .map(|at| slots.get(&at).and_then(|frame| frame.hosts.get(name)))
            .collect();
        let cpu: Vec<_> = samples
            .iter()
            .map(|sample| sample.and_then(|p| p.cpu))
            .collect();
        let memory: Vec<_> = samples
            .iter()
            .map(|sample| sample.and_then(|p| p.memory))
            .collect();
        let disks: Vec<_> = disks(row)
            .map(|(index, name)| {
                let values: Vec<_> = samples
                    .iter()
                    .map(|sample| sample.and_then(|p| p.disks.get(name)))
                    .collect();
                json!({"index":index,"values":values})
            })
            .collect();
        history.push(json!({"index":index,"host":name,"cpu":cpu,"memory":memory,"disks":disks}));
    }
    let last_observed = slots.values().map(|frame| frame.at).max();
    json!({"start":start,"step":SLOT,"generated_at":inventory["generated_at"],
           "last_observed_at":last_observed,"hosts":history})
}

/// Serialize a side file within the hard limit; the UI can name a refused projection.
pub(super) fn bounded(value: &Value, without: impl FnOnce() -> Value) -> Vec<u8> {
    let bytes = value.to_string().into_bytes();
    if bytes.len() <= PUBLIC_LIMIT {
        bytes
    } else {
        without().to_string().into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_history_publication_keeps_gaps_and_fits_four_computers_with_four_disks() {
        let now = 100 * DAY;
        let inventory = json!({"hosts":(0..4).map(|i| json!({
            "host":format!("fixture-node-{i}"),"last_contact_at":"observed",
            "resources":{"cores":{"used":7.1},"memory_gb":{"used":7.2}},
            "disks":(0..4).map(|d| json!({"name":format!("private-disk-{d}"),"used_gb":7.3})).collect::<Vec<_>>()
        })).collect::<Vec<_>>()});
        let mut missed = inventory.clone();
        missed["hosts"][0]["last_contact_at"] = Value::Null;
        let mut frames: Vec<_> = ((now - 7 * DAY)..=now)
            .step_by(SLOT as usize)
            .filter(|at| *at != now - 2 * SLOT)
            .map(|at| {
                Frame::capture(
                    at,
                    if at == now - SLOT {
                        &missed
                    } else {
                        &inventory
                    },
                )
            })
            .collect();
        // The most recent observation in one slot can itself be an unreachable computer.
        frames.push(Frame::capture(now - SLOT + 1, &missed));
        let page = project(&frames, &inventory, now);
        assert_eq!(page["hosts"][0]["cpu"][284], 7.1);
        assert_eq!(page["hosts"][0]["cpu"][285], Value::Null);
        assert_eq!(page["hosts"][0]["cpu"][286], Value::Null);
        assert_eq!(page["hosts"][0]["cpu"][287], 7.1);
        assert_eq!(page["hosts"][1]["disks"][0]["values"][286], 7.3);
        let encoded = page.to_string();
        assert!(encoded.len() < PUBLIC_LIMIT);
        assert!(!encoded.contains("private-"));
        assert_eq!(page["hosts"][0]["host"], "fixture-node-0");
    }
}
