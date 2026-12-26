//! Charts of the controller's five-minute observations: load per computer and writers at work.

use super::web_history;
use crate::throughput::page::{self, Chart, Dimensions, Point, State};
use pg_worker_core::resource_history::{Frame, DAY, HOUR};
use serde_json::Value;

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
