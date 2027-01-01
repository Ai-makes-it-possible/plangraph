//! Charts of the controller's five-minute observations: load per computer and writers at work.

use super::web_history;
use crate::throughput::page::{self, Chart, Dimensions, Point, State};
use pg_worker_core::resource_history::{disk_forecast, DiskForecast, Frame, DAY, HOUR};
use serde_json::{json, Value};

const WRITERS_NOTE: &str = "Hourly values cover the last 7 days and count listed agents with a recorded writer role; sessions without a recorded role are not counted. Tokens of these sessions are not measured.";
const WRITERS_NONE: &str = "No listed agent had a recorded writer role in these readings; sessions without a recorded role are not counted. Tokens of these sessions are not measured.";

/// Why the charts of the observations lack data at `now`; nothing while the samples arrive.
pub(super) fn samples_reason(
    history: Result<&[Frame], &'static str>,
    limit: i64,
    now: i64,
) -> Option<String> {
    let (state, last) = match history {
        Err(page::COLLECTOR_INACTIVE) => (State::NotSet, None),
        Err(_) => (State::Unreadable, None),
        Ok(frames) => match frames.iter().map(|frame| frame.at).max() {
            None => (State::Empty, None),
            Some(at) if now.saturating_sub(at) > limit => (State::Stale, Some(at)),
            Some(_) => (State::Ok, None),
        },
    };
    page::sentence("Agent readings", state, last)
}

/// Roll observed measurements into UTC daily means and writers into hourly means of the last
/// week, retaining sample counts and empty spans.
pub(super) fn load(
    inventory: &Value,
    history: Result<&[Frame], &'static str>,
    start: i64,
    now: i64,
) -> Vec<Chart> {
    let chart = |id, title, unit, missing| {
        Chart::new(
            id,
            title,
            unit,
            "Controller resource history · agents-view",
            true,
            missing,
        )
    };
    let daily = "Daily means use observed readings only. Missing contacts leave gaps. Readings older than seven days are thinned hourly.";
    let mut cpu = chart("cpu", "Processor load", "cores", daily);
    let mut memory = chart("memory", "Memory used", "GiB", daily);
    let mut disk = chart("disk", "Disk used", "GiB", daily);
    let mut writers = chart("writers", "Writers at work", "writers", WRITERS_NOTE);
    writers.step = Some(HOUR);
    match history {
        Ok(frames) => {
            if frames.is_empty() {
                for chart in [&mut cpu, &mut memory, &mut disk, &mut writers] {
                    chart.missing = page::COLLECTOR_INACTIVE;
                }
            }
            for (_, name, row) in web_history::hosts(inventory) {
                let base = Dimensions {
                    computer: Some(name.to_owned()),
                    ..Dimensions::default()
                };
                let disks: Vec<_> = web_history::disks(row)
                    .map(|(index, disk)| {
                        let dimensions = Dimensions {
                            label: Some(format!("{name} · Disk {}", index + 1)),
                            ..base.clone()
                        };
                        (disk, dimensions)
                    })
                    .collect();
                for frame in frames
                    .iter()
                    .filter(|frame| (start..=now).contains(&frame.at))
                {
                    let Some(host) = frame.hosts.get(name) else {
                        continue;
                    };
                    if let Some(value) = host.cpu {
                        cpu.add(base.clone(), page::point(frame.at, value));
                        page::note(&mut cpu.through, frame.at);
                    }
                    if let Some(value) = host.memory {
                        memory.add(base.clone(), page::point(frame.at, value));
                        page::note(&mut memory.through, frame.at);
                    }
                    for (name, dimensions) in &disks {
                        if let Some(value) = host.disks.get(*name) {
                            disk.add(dimensions.clone(), page::point(frame.at, *value));
                            page::note(&mut disk.through, frame.at);
                        }
                    }
                    // Older frames are thinned to one an hour and give no mean.
                    let recent = frame.at >= now - 7 * DAY;
                    if let Some(count) = host.writers.filter(|_| recent) {
                        let point = Point {
                            at: frame.at.div_euclid(HOUR) * HOUR,
                            value: f64::from(count),
                            samples: 1,
                            until: None,
                        };
                        writers.add(base.clone(), point);
                        page::note(&mut writers.through, frame.at);
                    }
                }
            }
        }
        Err(reason) => {
            for chart in [&mut cpu, &mut memory, &mut disk, &mut writers] {
                chart.missing = reason;
            }
        }
    }
    // Zeros from computers whose sessions record no role would read as "nobody works".
    let counted = writers
        .series
        .iter()
        .any(|series| series.values.iter().any(|point| point.value > 0.0));
    if !writers.series.is_empty() && !counted {
        writers.series.clear();
        writers.missing = WRITERS_NONE;
    }
    vec![cpu, memory, disk, writers]
}

/// Publish one estimate per eligible disk ordinal beside the timestamp of its inventory.
pub(super) fn drive_forecasts(inventory: &Value, frames: &[Frame], now: i64) -> Value {
    let Some(stamp) = inventory["generated_at"].as_str() else {
        return Value::Null;
    };
    let hosts: Vec<_> = web_history::hosts(inventory)
        .filter(|(_, _, row)| row["readable"] == true && row["stale"] != true)
        .map(|(_, host, row)| {
            let estimate = |name: &str, headroom| {
                disk_forecast(
                    now,
                    headroom,
                    frames.iter().filter_map(|frame| {
                        Some((frame.at, *frame.hosts.get(host)?.disks.get(name)?))
                    }),
                )
            };
            let disks: Vec<_> = web_history::disks(row)
                .filter_map(|(index, name)| {
                    let disk = &row["disks"][index];
                    let free = disk["free_gb"].as_f64()?;
                    let floor = disk["limit_gb"].as_f64();
                    let own = estimate(name, Some(free - floor.unwrap_or(0.0)));
                    let (result, full) = if own == DiskForecast::Reached {
                        (own, floor.is_none())
                    } else if let Some(letter) = disk["backing_drive"].as_str() {
                        let mut matching = web_history::disks(row)
                            .filter(|(i, _)| row["disks"][*i]["windows_drive"] == letter);
                        let backing = matching.next().filter(|_| matching.next().is_none());
                        let Some((i, backing_name)) =
                            backing.filter(|_| disk["usable_free_gb"].is_number())
                        else {
                            return Some(json!({"index":index,"status":"unknown_backing"}));
                        };
                        let windows = &row["disks"][i];
                        let windows_floor = windows["limit_gb"].as_f64();
                        let headroom = windows["free_gb"]
                            .as_f64()
                            .map(|free| free - windows_floor.unwrap_or(0.0));
                        let first = earlier(own, estimate(backing_name, headroom));
                        (
                            first,
                            if first == own {
                                floor.is_none()
                            } else {
                                windows_floor.is_none()
                            },
                        )
                    } else if disk["backing_unknown"] == true {
                        return Some(json!({"index":index,"status":"unknown_backing"}));
                    } else {
                        (own, floor.is_none())
                    };
                    let status = match result {
                        DiskForecast::Unmeasured => return None,
                        DiskForecast::Reached => "reached",
                        DiskForecast::ShortHistory => "short_history",
                        DiskForecast::NotFilling => "not_filling",
                        DiskForecast::BeyondYear => "beyond_year",
                        DiskForecast::Date(at) => {
                            return Some(json!({"index":index,"status":"date","at":at,"full":full}))
                        }
                    };
                    Some(json!({"index":index,"status":status,"full":full}))
                })
                .collect();
            json!({"host":host,"disks":disks})
        })
        .collect();
    json!({"inventory_at":stamp,"hosts":hosts})
}

/// Choose the earlier predicted constraint; short history can hide an earlier date.
fn earlier(own: DiskForecast, windows: DiskForecast) -> DiskForecast {
    use DiskForecast::*;
    match (own, windows) {
        (Reached, _) | (_, Reached) => Reached,
        (ShortHistory, _) | (_, ShortHistory) => ShortHistory,
        (Date(a), Date(b)) => Date(a.min(b)),
        (Date(at), _) | (_, Date(at)) => Date(at),
        (BeyondYear, _) | (_, BeyondYear) => BeyondYear,
        (NotFilling, _) | (_, NotFilling) => NotFilling,
        _ => Unmeasured,
    }
}

#[cfg(test)]
mod drive_tests {
    use super::*;
    use serde_json::json;

    /// Physical capacity is a forecast target even without a configured reserve.
    #[test]
    fn drives_forecast_full_capacity_and_keep_the_earlier_windows_target() {
        let now = 20 * DAY;
        let mut inventory = json!({"generated_at":"fixture-release","hosts":[{
            "host":"tower-1","readable":true,"last_contact_at":"fixture",
            "disks":[
                {"name":"D:","windows_drive":"D:","free_gb":56},
                {"name":"/","limit_gb":10,"free_gb":750,"backing_drive":"D:","usable_free_gb":56},
                {"name":"/full","free_gb":0},
                {"name":"/later","free_gb":400},
                {"name":"/flat","free_gb":8},
                {"name":"/new","free_gb":9}
            ]
        }]});
        let frames: Vec<_> = (0..=4)
            .map(|day| {
                for (index, used) in [10 + 3 * day, 10 + day, 30, 10 + day, 20]
                    .into_iter()
                    .enumerate()
                {
                    inventory["hosts"][0]["disks"][index]["used_gb"] = json!(used);
                }
                Frame::capture(now + (day - 4) * DAY, &inventory)
            })
            .collect();
        let page = drive_forecasts(&inventory, &frames, now);
        assert_eq!(
            page["hosts"][0]["disks"],
            json!([
                {"index":0,"status":"date","at":now + 56 * DAY / 3,"full":true},
                {"index":1,"status":"date","at":now + 56 * DAY / 3,"full":true},
                {"index":2,"status":"reached","full":true},
                {"index":3,"status":"beyond_year","full":true},
                {"index":4,"status":"not_filling","full":true},
                {"index":5,"status":"short_history","full":true}
            ])
        );
    }

    /// The Windows drive can reach its limit first, and an unknown backing has no countdown.
    #[test]
    fn drives_publish_the_earlier_limit_through_the_masked_inventory() {
        let now = 20 * DAY;
        let mut inventory = json!({"generated_at":"fixture-release", "hosts":[{
            "host":"tower-1", "readable":true, "last_contact_at":"fixture",
            "disks":[
                {"name":"/data","free_gb":50,"limit_gb":10,"backing_drive":"E:","usable_free_gb":12},
                {"name":"E:","windows_drive":"E:","free_gb":12,"limit_gb":4},
                {"name":"/","free_gb":100,"limit_gb":2,"backing_unknown":true},
                {"name":"[redacted]","free_gb":7,"limit_gb":1},
                {"name":"/empty","free_gb":3,"limit_gb":4}
            ]
        }]});
        let frames: Vec<_> = (0..=4)
            .map(|day| {
                inventory["hosts"][0]["disks"][0]["used_gb"] = json!(10 + day);
                inventory["hosts"][0]["disks"][1]["used_gb"] = json!(10 + 4 * day);
                Frame::capture(now + (day - 4) * DAY, &inventory)
            })
            .collect();
        let found = super::drive_forecasts(&inventory, &frames, now);
        assert_eq!(found["inventory_at"], "fixture-release");
        let rows = &found["hosts"][0]["disks"];
        assert_eq!(rows[0]["at"], now + 2 * DAY);
        assert_eq!(rows[0]["status"], "date");
        assert_eq!(rows[0]["full"], false);
        assert_eq!(rows[1]["at"], now + 2 * DAY);
        assert_eq!(rows[2]["status"], "unknown_backing");
        assert_eq!(rows[3]["index"], 4);
        assert_eq!(rows[3]["status"], "reached");
        assert!(!found.to_string().contains("[redacted]"));
    }
}
