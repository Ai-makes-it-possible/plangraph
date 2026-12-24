//! Durable feeder notice totals and continuous per-host streaks.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
};

pub(crate) const FILE: &str = "notices.json";
const MAX_GAP: i64 = super::shadow::WINDOW_SECONDS;
const ALARM_AGE: i64 = 24 * 60 * 60;

/// What a tick notices without refusing. Variants are declared in the order of their names.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub(crate) enum NoticeKind {
    QuotaBookingUnreadable,
    QuotaStale,
    WindowsRamLiveProbe,
}

impl NoticeKind {
    /// Whether the tick decided without one of its sources, so shadow evidence is incomplete.
    pub(crate) fn source_gap(self) -> bool {
        match self {
            Self::QuotaBookingUnreadable | Self::QuotaStale | Self::WindowsRamLiveProbe => true,
        }
    }
}

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct Notice {
    pub count: u64,
    pub since: Option<i64>,
    pub last_seen: i64,
}

impl Notice {
    /// Require repeated observations across the full window and a recent tick.
    pub(crate) fn overdue(&self, now: i64) -> bool {
        self.count >= 2
            && self
                .since
                .is_some_and(|since| self.last_seen.saturating_sub(since) >= ALARM_AGE)
            && (0..=MAX_GAP).contains(&now.saturating_sub(self.last_seen))
    }
}

/// The start of the latest continuous range, after joining every overlapping or close span.
pub(crate) fn continuous_start(
    spans: impl IntoIterator<Item = (i64, i64)>,
    gap: i64,
) -> Option<i64> {
    let mut spans: Vec<_> = spans.into_iter().collect();
    spans.sort_unstable();
    let mut spans = spans.into_iter();
    let (mut start, mut end) = spans.next()?;
    for (next_start, next_end) in spans {
        if next_start.saturating_sub(end) <= gap {
            end = end.max(next_end);
        } else {
            (start, end) = (next_start, next_end);
        }
    }
    Some(start)
}

pub(crate) type History = BTreeMap<String, BTreeMap<String, Notice>>;

/// A stored history under the computers' current names. The streaks one computer kept under
/// several names are joined across any gaps bridged by another observation.
pub(crate) fn parse(bytes: &[u8], known: &super::KnownNames) -> serde_json::Result<History> {
    let stored: History = serde_json::from_slice(bytes)?;
    let mut grouped = BTreeMap::<_, Vec<Notice>>::new();
    for (host, kinds) in stored {
        let host = super::host_id(&host, known);
        for (kind, notice) in kinds {
            grouped
                .entry((host.clone(), kind))
                .or_default()
                .push(notice);
        }
    }
    let mut current = History::new();
    for ((host, kind), mut notices) in grouped {
        notices.sort_by_key(|notice| Reverse(notice.last_seen));
        let spans = notices
            .iter()
            .map_while(|notice| Some((notice.since?, notice.last_seen)));
        let notice = Notice {
            count: notices
                .iter()
                .map(|notice| notice.count)
                .fold(0, u64::saturating_add),
            since: continuous_start(spans, MAX_GAP),
            last_seen: notices[0].last_seen,
        };
        current.entry(host).or_default().insert(kind, notice);
    }
    Ok(current)
}

/// Read a single atomic snapshot, accepting the first tick on a new installation.
fn read(path: &Path, known: &super::KnownNames) -> io::Result<History> {
    match fs::read(path) {
        Ok(bytes) => Ok(parse(&bytes, known)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(History::new()),
        Err(error) => Err(error),
    }
}

/// Publish one observation for a live or recorded shadow tick. Diagnostic dry ticks expose
/// existing counts and report a newly seen kind once without writing state.
pub(super) fn observe(
    state: &Path,
    known: &super::KnownNames,
    row: &mut Value,
    now: i64,
    persist: bool,
) -> io::Result<()> {
    let Some(kinds) = row["notice_kinds"].as_array() else {
        return Ok(());
    };
    let kinds: BTreeSet<&str> = kinds.iter().filter_map(Value::as_str).collect();
    let host = super::host_id(row["host"].as_str().unwrap_or("unknown"), known);
    let path = state.join(FILE);
    let _lock = if persist {
        fs::create_dir_all(state)?;
        Some(crate::atomic::try_lock(&path)?)
    } else {
        None
    };
    let mut history = read(&path, known)?;
    let entries = history.entry(host).or_default();
    if persist {
        for (kind, entry) in entries.iter_mut() {
            if now >= entry.last_seen && !kinds.contains(kind.as_str()) {
                entry.since = None;
            }
        }
        for &kind in &kinds {
            let entry = entries.entry(kind.to_owned()).or_default();
            if now >= entry.last_seen {
                if now.saturating_sub(entry.last_seen) > MAX_GAP || entry.since.is_none() {
                    entry.since = Some(now);
                }
                entry.last_seen = now;
                entry.count = entry.count.saturating_add(1);
            }
        }
    }
    let mut counts: BTreeMap<_, _> = entries.iter().map(|(k, v)| (k.clone(), v.count)).collect();
    for kind in kinds {
        counts.entry(kind.to_owned()).or_insert(1);
    }
    if persist {
        crate::atomic::write(&path, &serde_json::to_vec(&history)?)?;
    }
    row["notice_counts"] = json!(counts);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A healthy tick resets only its host's streak and leaves cumulative totals intact.
    #[test]
    fn notice_history_keeps_hosts_and_kinds_independent() {
        let state = tempfile::tempdir().unwrap();
        let known = super::super::KnownNames::new();
        let tick = |host: &str, kinds: &[&str], now| {
            let mut row = json!({"host":host,"notice_kinds":kinds});
            observe(state.path(), &known, &mut row, now, true).unwrap();
            row["notice_counts"].clone()
        };
        tick(
            "fixture-a",
            &["quota_stale", "windows_ram_live_probe"],
            10_000,
        );
        tick("fixture-b", &["quota_stale"], 10_120);
        assert_eq!(
            tick("fixture-a", &["quota_stale"], 10_240),
            json!({"quota_stale":2,"windows_ram_live_probe":1})
        );
        tick("fixture-b", &["quota_stale"], 10_120 + MAX_GAP + 1);
        let history = read(&state.path().join(FILE), &known).unwrap();
        assert_eq!(history["fixture-a"]["quota_stale"].since, Some(10_000));
        assert_eq!(history["fixture-a"]["windows_ram_live_probe"].since, None);
        assert_eq!(history["fixture-b"]["quota_stale"].count, 2);
        assert_eq!(
            history["fixture-b"]["quota_stale"].since,
            Some(10_120 + MAX_GAP + 1)
        );
    }

    /// Three names of one computer, each with a part of one streak, join in the order it ran.
    #[test]
    fn a_streak_kept_under_three_names_joins_oldest_first() {
        let part = |from: i64| {
            json!({"quota_stale":{"since":from * MAX_GAP,"last_seen":(from + 1) * MAX_GAP,
                "count":1}})
        };
        let stored = json!({"workstation":part(0),"ws":part(2),"ws-build":part(4)});
        let known = super::super::KnownNames::new();
        let history = parse(stored.to_string().as_bytes(), &known).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history["ws-build"]["quota_stale"].since, Some(0));
        assert_eq!(history["ws-build"]["quota_stale"].count, 3);
    }

    /// A later span can bridge ranges that looked disjoint in observation order.
    #[test]
    fn a_notice_range_bridges_two_previously_disjoint_ranges() {
        let part = |since: i64, last: i64| json!({"quota_stale":{"since":since * 60,"last_seen":last * 60,"count":1}});
        let known = super::super::KnownNames::from([
            ("fixture-a".into(), "fixture".into()),
            ("fixture-b".into(), "fixture".into()),
            ("fixture-c".into(), "fixture".into()),
        ]);
        let stored = json!({"fixture-a":part(0, 10),"fixture-b":part(50, 60),
            "fixture-c":part(20, 70)});
        let history = parse(stored.to_string().as_bytes(), &known).unwrap();
        let notice = &history["fixture"]["quota_stale"];
        assert_eq!(notice.since, Some(0));
        assert_eq!(notice.last_seen, 70 * 60);
        assert_eq!(notice.count, 3);
    }
}
