//! When the Keeper recorded the ends of items. Its change log is read by a thread of its own,
//! whole once and then only what is new, and only the latest end of each item is kept.
use crate::fleet_msg::endpoint::Keeper;
use crate::fleet_msg::Failure;
use chrono::{SecondsFormat, Utc};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// For one reading of the change log; the first one is the whole of it.
const READ_LIMIT: Duration = Duration::from_secs(120);
/// Between the starts of two readings of the change log, whoever asks: the keeper holds its
/// lock for each.
const READ_EVERY: Duration = Duration::from_secs(30);
/// The kinds of entry that end an item.
const ENDS: [&str; 2] = ["answered", "cancelled"];

/// Per item key, as logged, the latest entry of each kind with its number.
pub(super) type Ends = BTreeMap<String, BTreeMap<&'static str, (i64, Value)>>;

#[derive(Default)]
struct Known {
    ends: Ends,
    /// The last event that was read.
    head: i64,
    loaded: bool,
    reading: bool,
    /// The last reading did not succeed.
    failed: bool,
    /// When the last reading started, and when the last one that succeeded ended.
    asked: Option<Instant>,
    read_at: Option<String>,
}

impl Known {
    /// The event to read after, when a reading is due at `now`; it then counts as running.
    fn claim(&mut self, now: Instant) -> Option<i64> {
        let since = |asked| now.duration_since(asked);
        let recent = self.asked.is_some_and(|asked| since(asked) < READ_EVERY);
        if self.reading || recent {
            return None;
        }
        (self.reading, self.asked) = (true, Some(now));
        Some(self.head)
    }
}

/// What is held of the change log.
pub(super) struct Held {
    pub ends: Ends,
    /// The first reading is still to come.
    pub loading: bool,
    /// The last reading did not succeed, so what is held is from before it.
    pub failed: bool,
    pub read_at: Option<String>,
}

#[derive(Default)]
struct Shared {
    known: Mutex<Known>,
    read: Condvar,
}

pub(super) struct History {
    keeper: Arc<Keeper>,
    shared: Arc<Shared>,
}

fn held(known: &Mutex<Known>) -> MutexGuard<'_, Known> {
    known.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Add what `log` says to the ends, and remember how far it goes.
fn note(known: &mut Known, log: &Value) -> Result<(), ()> {
    let entries = log["entries"].as_array().ok_or(())?;
    for entry in entries {
        let kind = ENDS.iter().find(|kind| entry["type"] == **kind);
        let (Some(kind), Some(key), Some(seq)) =
            (kind, entry["key"].as_str(), entry["seq"].as_i64())
        else {
            continue;
        };
        let end = json!({"at": entry["ts"], "by": entry["by"]});
        known
            .ends
            .entry(key.into())
            .or_default()
            .insert(kind, (seq, end));
    }
    known.head = log["head_seq"].as_i64().ok_or(())?.max(known.head);
    (known.loaded, known.failed) = (true, false);
    known.read_at = Some(Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true));
    Ok(())
}

impl History {
    pub fn new(keeper: Keeper) -> Self {
        Self {
            keeper: Arc::new(keeper),
            shared: Arc::default(),
        }
    }

    /// Start a reading when one is due.
    fn refresh(&self, known: &mut Known) {
        let Some(since) = known.claim(Instant::now()) else {
            return;
        };
        let (keeper, shared) = (self.keeper.clone(), self.shared.clone());
        std::thread::spawn(move || {
            let query = [
                ("since".to_owned(), since.to_string()),
                ("fmt".to_owned(), "json".to_owned()),
            ];
            let log = keeper.get("changelog", &query, Some(READ_LIMIT));
            let mut known = held(&shared.known);
            known.reading = false;
            let read = match log {
                Ok(log) => note(&mut known, &log)
                    .map_err(|()| "the keeper returned no change log".to_owned()),
                Err(Failure::Refused(reason) | Failure::Transport(reason)) => Err(reason),
            };
            if let Err(reason) = read {
                known.failed = true;
                eprintln!("owner-web: cannot read the change log: {reason}");
            }
            shared.read.notify_all();
        });
    }

    /// What is held after waiting at most `wait` for a reading that runs; `None` when the last
    /// one did not succeed and nothing is held.
    pub fn ends(&self, wait: Duration) -> Option<Held> {
        let mut known = held(&self.shared.known);
        self.refresh(&mut known);
        let (known, _) = self
            .shared
            .read
            .wait_timeout_while(known, wait, |known| known.reading)
            .unwrap_or_else(PoisonError::into_inner);
        let nothing = known.failed && !known.loaded && !known.reading;
        (!nothing).then(|| Held {
            ends: known.ends.clone(),
            loading: !known.loaded,
            failed: known.failed && known.loaded,
            read_at: known.read_at.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(head: i64, entries: Vec<Value>) -> Value {
        json!({"head_seq": head, "entries": entries})
    }

    #[test]
    fn a_reading_is_due_once_in_30_seconds_and_goes_on_after_the_last_event() {
        let mut known = Known::default();
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        assert_eq!(known.claim(start), Some(0));
        assert_eq!(known.claim(after(31)), None, "one runs");
        note(&mut known, &log(4, Vec::new())).unwrap();
        known.reading = false;
        assert_eq!(known.claim(after(29)), None);
        assert_eq!(known.claim(after(30)), Some(4));
        // Also after a reading that did not succeed.
        (known.reading, known.failed) = (false, true);
        assert_eq!(known.claim(after(31)), None);
        assert_eq!(known.claim(after(60)), Some(4));
    }

    #[test]
    fn only_the_latest_end_of_each_item_is_kept() {
        let mut known = Known::default();
        let entry = |seq: i64, kind: &str| json!({"seq": seq, "type": kind, "key": "demo:A", "ts": seq, "by": "desk"});
        note(
            &mut known,
            &log(3, vec![entry(1, "answered"), entry(2, "created")]),
        )
        .unwrap();
        note(
            &mut known,
            &log(9, vec![entry(7, "answered"), entry(8, "cancelled")]),
        )
        .unwrap();
        let ends = &known.ends["demo:A"];
        assert_eq!((ends.len(), ends["answered"].0, known.head), (2, 7, 9));
        assert!(note(&mut known, &json!({})).is_err());
    }

    /// Run by hand for the numbers of a long history: `--ignored --nocapture`.
    #[test]
    #[ignore = "a measurement"]
    fn a_hundred_thousand_entries() {
        let entries: Vec<Value> = (1..=100_000)
            .map(|seq| {
                let kind = ["created", "closed", "answered", "cancelled"][seq as usize % 4];
                json!({"seq": seq, "type": kind, "key": format!("demo:ITEM-{}", seq / 2),
                    "ts": "2030-01-02T10:00:00Z", "by": "desk", "title": "A title of the usual length"})
            })
            .collect();
        let text = log(100_000, entries).to_string();
        let start = std::time::Instant::now();
        let read: Value = serde_json::from_str(&text).unwrap();
        let mut known = Known::default();
        note(&mut known, &read).unwrap();
        let kept: usize = known
            .ends
            .iter()
            .map(|(key, ends)| {
                key.len()
                    + ends
                        .values()
                        .map(|(_, end)| end.to_string().len())
                        .sum::<usize>()
            })
            .sum();
        println!(
            "{} bytes read, parsed and noted in {:?}; {} items kept, {} bytes of text",
            text.len(),
            start.elapsed(),
            known.ends.len(),
            kept
        );
        // The peak of the whole test process, its input included; only Linux says it.
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        println!(
            "{:?}",
            status.lines().find(|line| line.starts_with("VmHWM"))
        );
    }
}
