//! Bounded ownership projection for records too large for the general reader.
use super::{open_record, ReadError, MAX_RECORD_BYTES};
use serde::{
    de::{self, DeserializeSeed, IgnoredAny, MapAccess, Visitor},
    Deserializer,
};
use serde_json::{Map, Value};
use std::{
    cell::Cell,
    fmt,
    io::{self, BufReader, Read},
    path::Path,
};

const MAX_PROJECTION_BYTES: u64 = 512 * 1024 * 1024;
const FIELD_BYTES: u64 = 64 * 1024;
const BRIEF_BYTES: u64 = 1024 * 1024;

/// Keep only the fields used by lane ownership, skipping large diagnostic strings.
pub(super) fn read(path: &Path) -> Result<Value, ReadError> {
    let file = open_record(path).map_err(|_| ReadError::Invalid)?;
    let size = file.metadata().map_err(|_| ReadError::Invalid)?.len();
    if !(MAX_RECORD_BYTES + 1..=MAX_PROJECTION_BYTES).contains(&size) {
        return Err(ReadError::Invalid);
    }
    let budget = Budget::default();
    let reader = Bounded {
        inner: BufReader::new(file),
        budget: &budget,
    };
    let mut json = serde_json::Deserializer::from_reader(reader);
    let result = json
        .deserialize_map(Fields {
            budget: &budget,
            manifest: false,
        })
        .and_then(|value| json.end().map(|()| value));
    let value = result.map_err(|_| ReadError::Invalid)?;
    (budget.offset.get() <= MAX_PROJECTION_BYTES)
        .then_some(value)
        .ok_or(ReadError::Invalid)
}

#[derive(Default)]
struct Budget {
    offset: Cell<u64>,
    field_end: Cell<Option<u64>>,
}

impl Budget {
    /// Limit bytes consumed by one retained field, restoring the previous limit afterward.
    fn field<T>(&self, bytes: u64, read: impl FnOnce() -> T) -> T {
        let end = self.offset.get() + bytes;
        let previous = self.field_end.replace(Some(end));
        let result = read();
        self.field_end.set(previous);
        result
    }
}

struct Bounded<'a, R> {
    inner: R,
    budget: &'a Budget,
}

impl<R: Read> Read for Bounded<'_, R> {
    /// Enforce both limits during parsing, before serde can allocate for a large retained value.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let offset = self.budget.offset.get();
        let end = self
            .budget
            .field_end
            .get()
            .unwrap_or(MAX_PROJECTION_BYTES + 1);
        let available = end.min(MAX_PROJECTION_BYTES + 1).saturating_sub(offset);
        if available == 0 {
            return Err(io::Error::other("oversized record projection limit"));
        }
        let limit = buf.len().min(available as usize);
        let read = self.inner.read(&mut buf[..limit])?;
        self.budget.offset.set(offset + read as u64);
        Ok(read)
    }
}

#[derive(Clone, Copy)]
struct Fields<'a> {
    budget: &'a Budget,
    manifest: bool,
}

impl<'de> DeserializeSeed<'de> for Fields<'_> {
    type Value = Value;

    /// Project the manifest, accepting null and legacy scalar manifests as having no brief.
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        self.budget
            .field(FIELD_BYTES, || deserializer.deserialize_any(self))
    }
}

impl<'de> Visitor<'de> for Fields<'_> {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("run ownership fields")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut input: A) -> Result<Value, A::Error> {
        // A manifest object is streamed member by member, with its own field caps.
        if self.manifest {
            self.budget.field_end.set(None);
        }
        let mut output = Map::new();
        loop {
            let Some(key) = self.budget.field(256, || input.next_key::<String>())? else {
                break;
            };
            let value = match (self.manifest, key.as_str()) {
                (true, "brief") => self.budget.field(BRIEF_BYTES, || input.next_value())?,
                (false, "manifest") => input.next_value_seed(Self {
                    manifest: true,
                    ..self
                })?,
                (
                    false,
                    "status" | "survivors" | "role" | "overflow_remote" | "origin_receipt"
                    | "item_key" | "item_keys" | "lane_admitted" | "fleet_session_name" | "run_id"
                    | "run_kind" | "review_dir",
                ) => self.budget.field(FIELD_BYTES, || input.next_value())?,
                _ => {
                    input.next_value::<IgnoredAny>()?;
                    continue;
                }
            };
            if output.insert(key, value).is_some() {
                return Err(de::Error::custom("duplicate run ownership field"));
            }
        }
        Ok(Value::Object(output))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E: de::Error>(self, _: bool) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_i64<E: de::Error>(self, _: i64) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_u64<E: de::Error>(self, _: u64) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_f64<E: de::Error>(self, _: f64) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_str<E: de::Error>(self, _: &str) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Value::Null)
    }
}
