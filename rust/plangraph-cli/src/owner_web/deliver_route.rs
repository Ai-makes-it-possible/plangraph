//! Select recipients, deliver reserved routes and follow their acknowledgment.
use super::{
    asker, blocked, line, said, write_local, Delivery, Folder, Record, Route, Sent, KEEPER_LIMIT,
    UNTAKEN,
};
use crate::pass::folder;
use chrono::{DateTime, Utc};
use pg_worker_core::turn_budget::safe_name;
use std::path::Path;

impl Delivery {
    /// Select a route once, before touching its event files.
    pub(super) fn select(&self, key: &str, seq: i64) -> Result<Route, String> {
        let query = [("key", key), ("fmt", "json")].map(|(n, v)| (n.to_owned(), v.to_owned()));
        let item = self
            .keeper
            .get("show", &query, Some(KEEPER_LIMIT))
            .map_err(said)?;
        let asker = asker(&item);
        let to = asker.filter(|role| self.folder.can_queue(role));
        let why = match (asker, to) {
            (None, _) => Some("not delivered, the item names no asking session".to_owned()),
            (Some(role), None) => Some(format!(
                "no registered pass listener for {role} in this folder"
            )),
            _ => None,
        };
        let role = to.unwrap_or(&self.overseer);
        if why.is_some() {
            Self::require_listener(&self.folder, role)?;
        }
        Ok(Route {
            seq,
            role: role.into(),
            seen_before: why.as_ref().and_then(|_| self.folder.seen_version(role)),
            reason: why,
            urgent: blocked(&item),
            folder: self.folder.0.clone(),
        })
    }

    /// Retry the reserved destination, including an append interrupted before the ledger write.
    pub(super) fn send(
        &self,
        file: &Path,
        record: &mut Record,
        key: &str,
        now: DateTime<Utc>,
    ) -> Result<Sent, String> {
        let mut route = record.pending[key].clone();
        if !safe_name(&route.role) {
            return Err("invalid reserved notice role".into());
        }
        let rest = line(key, route.seq, route.reason.as_deref());
        let mut folder = Folder(route.folder.clone());
        let existing = |folder: &Folder, role: &str| {
            folder
                .notice_line(role, &rest)
                .map_err(|error| format!("cannot read the events of {role}: {error}"))
        };
        if folder.0 != self.folder.0 && existing(&folder, &route.role)?.is_none() {
            folder = self.folder.clone();
            route.folder = folder.0.clone();
            route.seen_before = folder.seen_version(&route.role);
            record.pending.insert(key.to_owned(), route.clone());
            write_local(file, record)
                .map_err(|error| format!("cannot move reserved notice: {error}"))?;
        }
        let fallback = route.reason.is_some();
        let role = &route.role;
        let number = if fallback {
            match existing(&folder, role)? {
                Some(number) => number,
                None => {
                    Self::require_listener(&folder, role)?;
                    let mark = folder.seen_version(role);
                    if mark != route.seen_before {
                        route.seen_before = mark;
                        record.pending.insert(key.to_owned(), route.clone());
                        write_local(file, record).map_err(|error| {
                            format!("cannot reserve notice acknowledgment: {error}")
                        })?;
                    }
                    Self::append(&folder, role, &rest, now)?
                }
            }
        } else {
            Self::append(&folder, role, &rest, now)?
        };
        if route.urgent {
            folder
                .urgent_once(role, number, &folder::clock(now), &rest)
                .map_err(|error| format!("cannot write the urgent file of {role}: {error}"))?;
        }
        Ok(Sent {
            seq: route.seq,
            to: (!fallback).then(|| role.clone()),
            line: number,
            at: now,
            told: false,
            taken: None,
            origin: Some(folder.0),
            fallback: fallback.then_some(route),
        })
    }

    /// Taken once the asker's seen mark has passed the line; else the overseer is told once.
    pub(super) fn follow_up(
        &self,
        key: &str,
        sent: &mut Sent,
        now: DateTime<Utc>,
    ) -> Result<bool, String> {
        if let Some(route) = &sent.fallback {
            if sent.told || !safe_name(&route.role) {
                return Ok(false);
            }
            let folder = Folder(route.folder.clone());
            let rest = line(key, sent.seq, route.reason.as_deref());
            let fresh = folder
                .seen_version(&route.role)
                .is_some_and(|mark| Some(mark) != route.seen_before);
            if fresh
                && folder
                    .has_seen_notice(&route.role, sent.line, &rest)
                    .map_err(|error| error.to_string())?
            {
                sent.told = true;
                sent.taken = Some(now);
                return Ok(true);
            }
            return Ok(false);
        }
        let Some(role) = sent.to.as_deref().filter(|_| sent.taken.is_none()) else {
            return Ok(false);
        };
        if !safe_name(role) {
            return Err("invalid delivered notice role".into());
        }
        let origin = sent
            .origin
            .clone()
            .map_or_else(|| self.folder.clone(), Folder);
        let seen = origin
            .has_seen_notice(role, sent.line, &line(key, sent.seq, None))
            .map_err(|error| format!("cannot read the events of {role}: {error}"))?;
        if seen {
            sent.taken = Some(now);
        } else if !sent.told && now - sent.at >= UNTAKEN {
            let why = format!(
                "{role} has not taken it {} minutes after delivery",
                UNTAKEN.num_minutes()
            );
            let rest = line(key, sent.seq, Some(&why));
            self.append_overseer(&rest, now)?;
            sent.told = true;
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    /// Escalate to an actively listening overseer.
    pub(super) fn append_overseer(&self, rest: &str, now: DateTime<Utc>) -> Result<usize, String> {
        Self::require_listener(&self.folder, &self.overseer)?;
        Self::append(&self.folder, &self.overseer, rest, now)
    }

    /// A completed wait cannot accept an overseer notice on its own.
    fn require_listener(folder: &Folder, role: &str) -> Result<(), String> {
        folder
            .listening(role)
            .then_some(())
            .ok_or_else(|| format!("no active pass listener for {role}"))
    }

    /// Add the line to the selected role's events once; its number there.
    fn append(
        folder: &Folder,
        role: &str,
        rest: &str,
        now: DateTime<Utc>,
    ) -> Result<usize, String> {
        folder::append_once(&folder.file(role, "events"), &folder::clock(now), rest)
            .map_err(|error| format!("cannot write the events of {role}: {error}"))
    }
}
