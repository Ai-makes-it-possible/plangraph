//! Closed items of one tick, from the Keeper snapshot.
use super::{
    completions, database,
    database::Items,
    read_input,
    sources::{Source, State},
    timestamp, Hour,
};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

/// Count closed items from the Keeper snapshot, for this window and for earlier hours without a
/// count. A snapshot that cannot serve the tick is named and counts nothing.
pub(super) fn closed_items(
    db: &database::Db,
    repo: &str,
    project: &str,
    keeper: &Path,
    window: std::ops::Range<i64>,
    hours: &mut BTreeMap<i64, Hour>,
) -> Result<(Value, Items, Source), String> {
    const NAME: &str = "keeper_snapshot";
    let older = db.unmeasured_hours(repo, window.start)?;
    let mut counted: BTreeMap<_, _> = older
        .iter()
        .chain(hours.keys())
        .map(|hour| (*hour, Hour::default()))
        .collect();
    let from = older.first().copied().unwrap_or(window.start);
    let mut items = Items {
        known: false,
        older: BTreeMap::new(),
    };
    match completions::snapshot(keeper, project, from, window.end, &mut counted) {
        Ok(snapshot) => {
            items.known = true;
            for (at, hour) in counted {
                match hours.get_mut(&at) {
                    Some(current) => current.items_closed = hour.items_closed,
                    None => {
                        items.older.insert(at, hour.items_closed);
                    }
                }
            }
            Ok((snapshot, items, Source::new(NAME, State::Ok)))
        }
        Err(_) => {
            let generated = read_input(keeper)
                .ok()
                .and_then(|data| timestamp(data["generated"].as_str()?).ok());
            let source = match generated {
                _ if keeper.as_os_str().is_empty() => Source::new(NAME, State::NotSet),
                Some(at) if at < window.end => Source {
                    name: NAME,
                    state: State::Stale,
                    last: Some(at),
                },
                _ => Source::new(NAME, State::Unreadable),
            };
            Ok((Value::Null, items, source))
        }
    }
}
