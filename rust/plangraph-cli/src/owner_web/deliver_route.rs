//! Select recipients, deliver reserved routes and follow their acknowledgment.
use super::{
    asker, blocked, line, said, write_local, Delivery, Folder, Record, Route, Sent, KEEPER_LIMIT,
    UNTAKEN,
};
use crate::pass::folder;
use chrono::{DateTime, Utc};
use pg_worker_core::turn_budget::safe_name;
use std::io;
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
            Self::require_listener(&self.folder, role).map_err(|error| error.to_string())?;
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
        let previous = Folder(route.folder.clone());
        if self.fallback_moved(&route) {
            let already_seen = previous
                .notice_line(&route.role, &rest)
                .is_ok_and(|number| {
                    number.is_some_and(|number| {
                        fallback_seen(&previous, &route, number, &rest).is_ok_and(|seen| seen)
                    })
                });
            if !already_seen {
                route = self.select(key, route.seq)?;
            }
        } else if previous.0 != self.folder.0
            && previous
                .notice_line(&route.role, &rest)
                .map_err(|error| format!("cannot read the events of {}: {error}", route.role))?
                .is_none()
        {
            if !self.folder.can_queue(&route.role) {
                return Err(format!(
                    "no registered pass listener for {} in this folder",
                    route.role
                ));
            }
            route.folder = self.folder.0.clone();
        }
        if route != record.pending[key] {
            record.pending.insert(key.to_owned(), route.clone());
            write_local(file, record)
                .map_err(|error| format!("cannot move reserved notice: {error}"))?;
        }
        let folder = Folder(route.folder.clone());
        let fallback = route.reason.is_some();
        let role = route.role.clone();
        let rest = line(key, route.seq, route.reason.as_deref());
        let number = Self::append(&folder, &role, &rest, now, || {
            if fallback {
                let mark = folder.seen_version(&role);
                if mark != route.seen_before {
                    route.seen_before = mark;
                    record.pending.insert(key.to_owned(), route.clone());
                    write_local(file, record).map_err(|error| {
                        io::Error::other(format!("cannot reserve notice acknowledgment: {error}"))
                    })?;
                }
                Self::require_listener(&folder, &role)?;
            }
            Ok(())
        })?;
        if route.urgent {
            folder
                .urgent_notice(&role, number, &folder::clock(now), &rest, route.seen_before)
                .map_err(|error| format!("cannot write the urgent file of {role}: {error}"))?;
        }
        Ok(Sent {
            seq: route.seq,
            to: (!fallback).then_some(role),
            line: number,
            at: now,
            told: false,
            taken: None,
            origin: Some(folder.0),
            fallback: fallback.then_some(route),
        })
    }

    pub(super) fn fallback_moved(&self, route: &Route) -> bool {
        route.reason.is_some() && (route.folder != self.folder.0 || route.role != self.overseer)
    }

    /// Taken once the asker's seen mark has passed the line; else the overseer is told once.
    pub(super) fn follow_up(
        &self,
        key: &str,
        sent: &mut Sent,
        now: DateTime<Utc>,
    ) -> Result<bool, String> {
        if let Some(route) = &sent.fallback {
            if sent.taken.is_some() || !safe_name(&route.role) {
                return Ok(false);
            }
            let folder = Folder(route.folder.clone());
            let rest = line(key, sent.seq, route.reason.as_deref());
            if fallback_seen(&folder, route, sent.line, &rest).map_err(|error| error.to_string())? {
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
            .has_seen_notice(role, sent.line, &line(key, sent.seq, None), None)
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
        Self::require_listener(&self.folder, &self.overseer).map_err(|error| error.to_string())?;
        Self::append(&self.folder, &self.overseer, rest, now, || {
            Self::require_listener(&self.folder, &self.overseer)
        })
    }

    /// A completed wait cannot accept an overseer notice on its own.
    fn require_listener(folder: &Folder, role: &str) -> io::Result<()> {
        folder
            .listening(role)
            .then_some(())
            .ok_or_else(|| io::Error::other(format!("no active pass listener for {role}")))
    }

    /// Add the line to the selected role's events once; its number there.
    fn append(
        folder: &Folder,
        role: &str,
        rest: &str,
        now: DateTime<Utc>,
        before_append: impl FnOnce() -> io::Result<()>,
    ) -> Result<usize, String> {
        folder::append_notice(
            &folder.file(role, "events"),
            &folder::clock(now),
            rest,
            before_append,
        )
        .map_err(|error| format!("cannot write the events of {role}: {error}"))
    }
}

fn fallback_seen(folder: &Folder, route: &Route, number: usize, rest: &str) -> io::Result<bool> {
    folder.has_seen_notice(&route.role, number, rest, route.seen_before)
}
