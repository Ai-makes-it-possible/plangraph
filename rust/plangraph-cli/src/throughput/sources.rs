//! The state of every source the collector reads, named in its output and at the charts.
use super::database::{database_error, table_exists};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};

/// A collector that has not stored a state for this long is itself the missing source.
pub(crate) const COLLECTOR_LIMIT: i64 = 3 * 3600;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum State {
    #[default]
    Ok,
    NotSet,
    Empty,
    Unreadable,
    Stale,
}

impl State {
    /// The state behind a stored name.
    pub(crate) fn named(name: &str) -> Option<Self> {
        [
            Self::Ok,
            Self::NotSet,
            Self::Empty,
            Self::Unreadable,
            Self::Stale,
        ]
        .into_iter()
        .find(|state| state.name() == name)
    }

    /// The stored and printed name.
    fn name(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::NotSet => "not_set",
            Self::Empty => "empty",
            Self::Unreadable => "unreadable",
            Self::Stale => "stale",
        }
    }
}

/// One source as a tick found it, with the time of its newest record where it has one.
#[derive(Debug, Default)]
pub(super) struct Source {
    pub name: &'static str,
    pub state: State,
    pub last: Option<i64>,
}

impl Source {
    /// Name a source without a record time.
    pub fn new(name: &'static str, state: State) -> Self {
        Self {
            name,
            state,
            last: None,
        }
    }

    /// A source with records is stale when its newest one is older than `limit` at `now`, and
    /// unreadable when none of them has a time that can be read.
    pub fn aged(name: &'static str, last: Option<i64>, now: i64, limit: i64) -> Self {
        let state = match last {
            Some(last) if now.saturating_sub(last) > limit => State::Stale,
            Some(_) => State::Ok,
            None => State::Unreadable,
        };
        Self { name, state, last }
    }
}

/// Format a record time as its UTC date.
fn date(at: i64) -> Option<String> {
    DateTime::<Utc>::from_timestamp(at, 0).map(|time| time.format("%Y-%m-%d").to_string())
}

/// Say at a chart why its source lacks data; nothing when the source was fine.
pub(crate) fn sentence(label: &str, state: State, last: Option<i64>) -> Option<String> {
    let last = last.and_then(date);
    let last = last.map(|day| format!("last record of {day}"));
    let text = match state {
        State::Ok => return None,
        State::NotSet => "no source set".to_owned(),
        State::Empty => "empty, nothing recorded yet".to_owned(),
        State::Unreadable => last.map_or_else(
            || "unreadable".to_owned(),
            |last| format!("unreadable, {last}"),
        ),
        State::Stale => last.unwrap_or_else(|| "out of date".to_owned()),
    };
    Some(format!("{label}: {text}."))
}

/// The states as the tick prints them.
pub(super) fn output(sources: &[Source]) -> Value {
    Value::Object(
        sources
            .iter()
            .map(|source| {
                let mut row = json!({"state": source.state.name()});
                if let Some(last) = source.last.and_then(date) {
                    row["last"] = json!(last);
                }
                (source.name.to_owned(), row)
            })
            .collect::<Map<_, _>>(),
    )
}

/// Weekly CI measurements come from their own timer; a tick reports how old the newest is.
pub(super) fn weekly_ci(db: &Connection, repo: &str, now: i64) -> Result<Source, String> {
    const NAME: &str = "weekly_ci";
    if !table_exists(db, "weekly_five_numbers").map_err(database_error)? {
        return Ok(Source::new(NAME, State::NotSet));
    }
    let last: Option<i64> = db
        .query_row(
            "SELECT MAX(unixepoch(week_until)) FROM weekly_five_numbers WHERE repo COLLATE NOCASE=?1",
            [repo],
            |row| row.get(0),
        )
        .map_err(database_error)?;
    Ok(match last {
        Some(_) => Source::aged(NAME, last, now, 14 * 86_400),
        None => Source::new(NAME, State::Empty),
    })
}

/// Replace the states of the previous tick.
pub(super) fn store(
    db: &Connection,
    repo: &str,
    checked: i64,
    sources: &[Source],
) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS throughput_source(
            repo TEXT NOT NULL, name TEXT NOT NULL, state TEXT NOT NULL, last INTEGER,
            checked INTEGER NOT NULL, PRIMARY KEY(repo,name)
        );",
    )?;
    super::repository_move::index_keys(db, "throughput_source")?;
    let mut insert = db.prepare(
        "INSERT INTO throughput_source VALUES(?1,?2,?3,?4,?5)
         ON CONFLICT DO UPDATE SET state=excluded.state,last=excluded.last,checked=excluded.checked",
    )?;
    for source in sources {
        insert.execute(params![
            repo,
            source.name,
            source.state.name(),
            source.last,
            checked
        ])?;
    }
    Ok(())
}

/// Why a chart fed by `name` lacks data at `now`; nothing when its source was fine.
pub(super) fn reason(
    db: &Connection,
    repo: &str,
    name: &str,
    label: &str,
    now: i64,
) -> Option<String> {
    let (state, last, checked) = db
        .query_row(
            "SELECT state,last,checked FROM throughput_source WHERE repo COLLATE NOCASE=?1 AND name=?2 ORDER BY checked DESC, repo LIMIT 1",
            [repo, name],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()
        .ok()??;
    if checked > now || now.saturating_sub(checked) > COLLECTOR_LIMIT {
        return date(checked).map(|day| format!("Collector: last record of {day}."));
    }
    sentence(label, State::named(&state)?, last)
}

/// Put states into the store as a tick at `checked` would have.
#[cfg(test)]
pub(super) fn tests_table(
    db: &Connection,
    repo: &str,
    checked: i64,
    rows: &[(&str, &str, Option<i64>)],
) {
    store(db, repo, checked, &[]).unwrap();
    for (name, state, last) in rows {
        db.execute(
            "INSERT OR REPLACE INTO throughput_source VALUES(?1,?2,?3,?4,?5)",
            params![repo, name, state, last, checked],
        )
        .unwrap();
    }
}
