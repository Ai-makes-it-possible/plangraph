//! The journal's four writes. Each runs inside the transaction its POST route opened.
use super::{policy, refuse, Answer, Caller, Item, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;

macro_rules! accept {
    ($step:expr) => {
        match $step? {
            Ok(value) => value,
            Err(refusal) => return Ok(Err(refusal)),
        }
    };
}

impl Caller<'_, '_> {
    pub(super) fn apply(&self, body: &Value) -> Answer {
        match body["op"].as_str() {
            Some("reserve") => self.reserve(body),
            Some("dispatch") => self.dispatch(body),
            Some("settle") => self.settle(body),
            Some("release") => self.release(body),
            _ => refuse(
                "validation",
                "op must be reserve, dispatch, settle or release",
            ),
        }
    }

    fn reserve(&self, body: &Value) -> Answer {
        let (Some(attempt), Some(members), Some(host)) = (
            text_field(body, "attempt"),
            members(body),
            text_field(body, "host"),
        ) else {
            return refuse("validation", "reserve needs attempt, host and members");
        };
        let mut items = Vec::new();
        let mut replayed = 0;
        for (key, epoch) in &members {
            let item = accept!(self.member(key));
            let history = self.history(key)?;
            if let Some(prior) = history.attempt(attempt) {
                if prior.epoch != *epoch || prior.actor != self.name {
                    return refuse("conflict", "attempt identity is already in use");
                }
                replayed += 1;
            }
            items.push((key, *epoch, item, history));
        }
        if replayed == items.len() {
            return Ok(Ok(
                json!({"granted":true,"replay":true,"limits":policy::limits()}),
            ));
        }
        if replayed > 0 {
            return refuse("conflict", "attempt identity is already in use");
        }
        let mut refusals = Vec::new();
        let mut inputs = Vec::new();
        for (key, epoch, item, history) in &items {
            accept!(self.hold(key, item, *epoch));
            let input = self.input(key, item)?;
            let state = history.state(&input, self.now as i64);
            if let Some(reason) = state.refusal {
                refusals.push(json!({"item_key":key,"reason":reason,"count":state.count,
                    "streak":state.streak,"next_eligible":state.next_eligible.and_then(policy::iso)}));
            }
            inputs.push(input);
        }
        if !refusals.is_empty() {
            return Ok(Ok(
                json!({"granted":false,"refusals":refusals,"limits":policy::limits()}),
            ));
        }
        for ((key, epoch, ..), input) in items.iter().zip(inputs) {
            self.append(
                key,
                policy::RESERVED,
                json!({"attempt":attempt,"epoch":epoch,"host":host,
                       "input":input.tuple,"spec":input.spec}),
            )?;
        }
        Ok(Ok(
            json!({"granted":true,"replay":false,"limits":policy::limits()}),
        ))
    }

    /// The single transition that lets the spawner run for a reservation.
    fn dispatch(&self, body: &Value) -> Answer {
        let (Some(attempt), Some(members), Some(status)) = (
            text_field(body, "attempt"),
            members(body),
            text_field(body, "status"),
        ) else {
            return refuse("validation", "dispatch needs attempt, status and members");
        };
        for (key, epoch) in &members {
            let item = accept!(self.member(key));
            let history = self.history(key)?;
            let Some(prior) = history
                .attempt(attempt)
                .filter(|prior| prior.actor == self.name && prior.epoch == *epoch)
            else {
                return refuse("not_found", format!("no reservation of {key} to dispatch"));
            };
            if prior.dispatched || prior.outcome.is_some() {
                let reason = if prior.dispatched {
                    "already_dispatched"
                } else {
                    "already_settled"
                };
                return Ok(Ok(json!({"dispatch":false,"reason":reason})));
            }
            accept!(self.hold(key, &item, *epoch));
        }
        for key in members.keys() {
            self.append(
                key,
                policy::DISPATCHED,
                json!({"attempt":attempt,"status":status}),
            )?;
        }
        Ok(Ok(json!({"dispatch":true})))
    }

    fn settle(&self, body: &Value) -> Answer {
        let (Some(attempt), Some(key), Some(outcome)) = (
            text_field(body, "attempt"),
            text_field(body, "key"),
            text_field(body, "outcome")
                .filter(|outcome| matches!(*outcome, "success" | "failure" | "capacity")),
        ) else {
            return refuse(
                "validation",
                "settle needs attempt, key and a known outcome",
            );
        };
        let item = accept!(self.member(key));
        let history = self.history(key)?;
        let Some(prior) = history.attempt(attempt) else {
            return Ok(Ok(json!({"settled":false,"known":false})));
        };
        if prior.actor != self.name {
            return refuse("forbidden", "only the claimant settles its attempt");
        }
        if let Some(disposition) = &prior.outcome {
            return Ok(Ok(
                json!({"settled":true,"replay":true,"disposition":disposition}),
            ));
        }
        if body["abandoned"] == true {
            if prior.dispatched {
                return Ok(Ok(json!({"settled":false,"reason":"dispatched"})));
            }
            if item.state == "claimed" && item.epoch == prior.epoch {
                return refuse(
                    "conflict",
                    format!("{key}: the original claim is still held"),
                );
            }
        }
        let reason: String = pg_worker_core::redact::redact(body["reason"].as_str().unwrap_or(""))
            .chars()
            .take(200)
            .collect();
        self.append(
            key,
            policy::SETTLED,
            json!({"attempt":attempt,"outcome":outcome,"reason":reason}),
        )?;
        let stopped = outcome == "failure" && self.record_stop(key, &item)?;
        Ok(Ok(
            json!({"settled":true,"replay":false,"disposition":outcome,"stopped":stopped}),
        ))
    }

    /// Record a newly reached stop and its one incident in the settlement's transaction.
    fn record_stop(&self, key: &str, item: &Item<'_>) -> Result<bool> {
        let history = self.history(key)?;
        let state = history.state(&self.input(key, item)?, self.now as i64);
        let Some(stop) = state.stopped.filter(|stop| !history.stops.contains(stop)) else {
            return Ok(false);
        };
        let (host, reason) = history
            .attempt(&stop)
            .map(|attempt| (attempt.host.as_str(), attempt.reason.as_str()))
            .unwrap_or_default();
        self.append(
            key,
            policy::STOPPED,
            json!({"attempt":stop,"failures":state.streak,"host":host,"reason":reason}),
        )?;
        if !matches!(item.state.as_str(), "done" | "cancelled") {
            let text = format!(
                "feeder stopped {key} after {} failed starts in a row; host {host}; last reason: {reason}",
                state.streak
            );
            self.append(key, "incident_appended", json!({ "text": text }))?;
            let now = self.store.method("_iso", &[&self.py.json(&self.now)?])?;
            let params = self.py.arguments(&[&now, &self.py.text(key)?])?;
            self.store.attr("conn")?.method(
                "execute",
                &[
                    &self.py.text("UPDATE items SET updated_at=? WHERE key=?")?,
                    &params,
                ],
            )?;
        }
        Ok(true)
    }

    /// The router's named release of a stop, or of an attempt nothing can prove either way.
    fn release(&self, body: &Value) -> Answer {
        if self.role != "router" {
            return refuse("forbidden", "only the router releases a feeder hold");
        }
        let (Some(key), Some(reference)) = (text_field(body, "key"), text_field(body, "reference"))
        else {
            return refuse("validation", "release needs key and a decision reference");
        };
        let Some(item) = self.item(key)? else {
            return refuse("not_found", format!("no item {key:?}"));
        };
        let history = self.history(key)?;
        let payload = match (text_field(body, "stop"), text_field(body, "attempt")) {
            (Some(stop), None) => {
                let state = history.state(&self.input(key, &item)?, self.now as i64);
                if state.stopped.as_deref() != Some(stop) {
                    return refuse(
                        "conflict",
                        format!("{key}: {stop:?} is not its current stop"),
                    );
                }
                json!({"attempt":stop,"stop":stop,"reference":reference})
            }
            (None, Some(attempt)) => {
                if history.attempt(attempt).is_none_or(|a| a.outcome.is_some()) {
                    return refuse("conflict", format!("{key}: no unresolved {attempt:?}"));
                }
                let Some(proof) = text_field(body, "proof") else {
                    return refuse("validation", "an unresolved attempt needs proof");
                };
                if item.state == "claimed" {
                    return refuse("conflict", format!("{key} is still claimed"));
                }
                json!({"attempt":attempt,"reference":reference,
                       "proof":pg_worker_core::redact::redact(proof)})
            }
            _ => return refuse("validation", "release names one stop or one attempt"),
        };
        self.append(key, policy::RELEASED, payload)?;
        Ok(Ok(json!({"released":true})))
    }
}

fn text_field<'a>(body: &'a Value, name: &str) -> Option<&'a str> {
    body[name].as_str().filter(|value| !value.is_empty())
}

/// Members in canonical key order, so row guards are always taken alike.
fn members(body: &Value) -> Option<BTreeMap<String, u64>> {
    let rows = body["members"].as_array().filter(|rows| !rows.is_empty())?;
    let members: BTreeMap<String, u64> = rows
        .iter()
        .map(|row| Some((row["key"].as_str()?.to_owned(), row["epoch"].as_u64()?)))
        .collect::<Option<_>>()?;
    (members.len() == rows.len()).then_some(members)
}
