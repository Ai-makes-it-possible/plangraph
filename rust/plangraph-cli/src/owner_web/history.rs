//! When the Keeper recorded the ends of items. Its change log is read by a thread of its own,
//! whole once and then only what is new, and only the latest end of each item is kept. The log
//! has no page size: each answer is read entry by entry up to a limit, and the next reading
//! goes on after the last whole entry.
use crate::fleet_msg::endpoint::Keeper;
use crate::fleet_msg::Failure;
use chrono::{SecondsFormat, Utc};
use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufReader, Read};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// For one answer of the change log.
const READ_LIMIT: Duration = Duration::from_secs(120);
/// What is read of one answer, the limit of the keeper client.
const PAGE: u64 = 64 << 20;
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
    /// The last event that was noted, kept between readings.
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
    /// The first reading is still to come, and none has failed after a part of it.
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

impl Known {
    /// Add what `entry` says to the ends; the log is read on after it.
    fn note(&mut self, entry: &Value) {
        let Some(seq) = entry["seq"].as_i64() else {
            return;
        };
        self.head = self.head.max(seq);
        let kind = ENDS.iter().find(|kind| entry["type"] == **kind);
        let (Some(kind), Some(key)) = (kind, entry["key"].as_str()) else {
            return;
        };
        let end = json!({"at": entry["ts"], "by": entry["by"]});
        self.ends
            .entry(key.into())
            .or_default()
            .insert(kind, (seq, end));
    }
}

/// One answer of the change log, whose entries are given on as each one is read; its
/// `head_seq`, when it has one and a list of entries.
struct Answer<'a>(&'a mut dyn FnMut(&Value));

impl<'de> DeserializeSeed<'de> for Answer<'_> {
    type Value = Option<i64>;
    fn deserialize<D: Deserializer<'de>>(self, from: D) -> Result<Self::Value, D::Error> {
        from.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Answer<'_> {
    type Value = Option<i64>;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a change log")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let (mut head, mut listed) = (None, false);
        while let Some(name) = map.next_key::<String>()? {
            match name.as_str() {
                "head_seq" => head = map.next_value()?,
                "entries" => {
                    map.next_value_seed(Entries(&mut *self.0))?;
                    listed = true;
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(head.filter(|_| listed))
    }
}

/// The list of entries, never held whole.
struct Entries<'a>(&'a mut dyn FnMut(&Value));

impl<'de> DeserializeSeed<'de> for Entries<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, from: D) -> Result<(), D::Error> {
        from.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Entries<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("the entries of a change log")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while let Some(entry) = seq.next_element::<Value>()? {
            (self.0)(&entry);
        }
        Ok(())
    }
}

/// Read the log after what is noted, one answer of at most `page` bytes after the other, as
/// `after` gives them. A reading that fails keeps what was noted before the failure.
fn read_log(
    known: &Mutex<Known>,
    page: u64,
    mut after: impl FnMut(i64) -> Result<Box<dyn Read>, String>,
) -> Result<(), String> {
    loop {
        let since = held(known).head;
        let mut log = BufReader::new(after(since)?.take(page));
        let mut from = serde_json::Deserializer::from_reader(&mut log);
        let mut note = |entry: &Value| held(known).note(entry);
        let read = Answer(&mut note)
            .deserialize(&mut from)
            .and_then(|head| from.end().map(|()| head));
        let mut known = held(known);
        match read {
            Ok(Some(head)) => {
                known.head = known.head.max(head);
                (known.loaded, known.failed) = (true, false);
                known.read_at = Some(Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true));
                return Ok(());
            }
            // Cut at the limit: the next answer starts after the last whole entry.
            Err(_) if log.get_ref().limit() == 0 && known.head > since => {}
            _ => return Err("the keeper returned no change log that could be read".into()),
        }
    }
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
        if known.claim(Instant::now()).is_none() {
            return;
        }
        let (keeper, shared) = (self.keeper.clone(), self.shared.clone());
        std::thread::spawn(move || {
            let read = read_log(&shared.known, PAGE, |since| {
                let query = [
                    ("since".to_owned(), since.to_string()),
                    ("fmt".to_owned(), "json".to_owned()),
                ];
                keeper
                    .stream("changelog", &query, Some(READ_LIMIT))
                    .map_err(|(Failure::Refused(reason) | Failure::Transport(reason))| reason)
            });
            let mut known = held(&shared.known);
            known.reading = false;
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
        let none = !known.loaded && known.head == 0;
        let nothing = known.failed && none && !known.reading;
        let failed = known.failed && !none;
        (!nothing).then(|| Held {
            ends: known.ends.clone(),
            loading: !known.loaded && !failed,
            failed,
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

    /// One answer that holds `log`, read whole.
    fn read(known: &Mutex<Known>, log: &Value) -> Result<(), String> {
        let text = log.to_string().into_bytes();
        read_log(known, PAGE, |_| {
            Ok(Box::new(std::io::Cursor::new(text.clone())))
        })
    }

    /// The answer of a keeper that holds `count` answered items, after the entry `since`.
    fn answered(count: i64, since: i64) -> Vec<u8> {
        let entries = (since + 1..=count).map(|seq| {
            json!({"seq": seq, "type": "answered", "key": format!("demo:{seq}"), "ts": seq,
                "by": "desk"})
        });
        log(count, entries.collect()).to_string().into_bytes()
    }

    /// A connection that is lost.
    struct Lost;

    impl Read for Lost {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::ConnectionReset.into())
        }
    }

    #[test]
    fn a_log_larger_than_one_page_is_read_page_after_page() {
        let known = Mutex::new(Known::default());
        let mut asked = Vec::new();
        read_log(&known, 400, |since| {
            asked.push(since);
            Ok(Box::new(std::io::Cursor::new(answered(50, since))))
        })
        .unwrap();
        let known = held(&known);
        assert_eq!((known.ends.len(), known.head, known.loaded), (50, 50, true));
        assert!(asked.len() > 5, "{asked:?}");
        assert!(asked.windows(2).all(|two| two[0] < two[1]), "{asked:?}");
    }

    #[test]
    fn a_failure_in_the_middle_keeps_what_was_read_and_is_read_on_from_there() {
        let known = Mutex::new(Known::default());
        let half = |since| {
            let mut text = answered(20, since);
            text.truncate(text.len() / 2);
            Ok(Box::new(std::io::Cursor::new(text).chain(Lost)) as Box<dyn Read>)
        };
        assert!(read_log(&known, PAGE, half).is_err());
        let (head, count, loaded) = {
            let known = held(&known);
            (known.head, known.ends.len(), known.loaded)
        };
        assert!(head > 0 && head < 20 && !loaded, "{head}");
        assert_eq!(count as i64, head);
        let mut asked = Vec::new();
        read_log(&known, PAGE, |since| {
            asked.push(since);
            Ok(Box::new(std::io::Cursor::new(answered(20, since))))
        })
        .unwrap();
        assert_eq!(asked, [head]);
        assert_eq!(held(&known).ends.len(), 20);
    }

    #[test]
    fn an_entry_that_no_page_holds_ends_the_reading() {
        let known = Mutex::new(Known::default());
        let mut asked = 0;
        let read = read_log(&known, 16, |since| {
            asked += 1;
            Ok(Box::new(std::io::Cursor::new(answered(3, since))))
        });
        assert!(read.is_err());
        assert_eq!(asked, 1);
    }

    #[test]
    fn a_reading_is_due_once_in_30_seconds_and_goes_on_after_the_last_event() {
        let mut known = Known::default();
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        assert_eq!(known.claim(start), Some(0));
        assert_eq!(known.claim(after(31)), None, "one runs");
        let shared = Mutex::new(known);
        read(&shared, &log(4, Vec::new())).unwrap();
        let mut known = shared.into_inner().unwrap();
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
        let known = Mutex::new(Known::default());
        let entry = |seq: i64, kind: &str| json!({"seq": seq, "type": kind, "key": "demo:A", "ts": seq, "by": "desk"});
        let first = log(3, vec![entry(1, "answered"), entry(2, "created")]);
        read(&known, &first).unwrap();
        let then = log(9, vec![entry(7, "answered"), entry(8, "cancelled")]);
        read(&known, &then).unwrap();
        assert!(read(&known, &json!({})).is_err());
        let known = held(&known);
        let ends = &known.ends["demo:A"];
        assert_eq!((ends.len(), ends["answered"].0, known.head), (2, 7, 9));
    }
}
