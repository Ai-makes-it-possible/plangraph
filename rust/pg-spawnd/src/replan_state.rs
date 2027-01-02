//! The one durable record of the replan a finally stopped run owes, and the one pure function
//! that decides it. Nobody else writes the state: callers feed `next` the event they saw, save
//! the state it returns, and act on the claim it names.
//!
//! The claim is held while the replan is wanted or failing inside the limits (5 attempts, one
//! hour from the first), goes over to the replan job once it is filed, and is released with an
//! incident on the item when the replan is impossible or the limits are reached: never held
//! without end, never silently free.
use serde_json::{json, Value};

/// Attempts to file the replan before the claim is released.
pub(crate) const MAX_ATTEMPTS: u64 = 5;
/// Seconds from the first wish after which the claim is released.
pub(crate) const MAX_HELD_SECS: u64 = 3600;

/// The record a run saves under `replan_state`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Replan {
    /// The replan is owed and no attempt is known yet.
    Wanted { since: u64 },
    /// A replan job of this content exists.
    Filed,
    /// The last attempts were refused.
    Failed {
        reason: String,
        attempts: u64,
        since: u64,
    },
    /// No replan can be filed or the limits are reached; `noted` says the incident is filed.
    Impossible { reason: String, noted: bool },
}

/// What a caller saw.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Event {
    /// The run is finally stopped and the record is read again.
    Due,
    /// The enqueue left a job of this content.
    Filed,
    /// The enqueue was refused or left no job; it can be tried again.
    Refused(String),
    /// The replan can never be filed.
    Impossible(String),
    /// The incident of the release is filed.
    Noted,
}

/// What the claim does now.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Claim {
    /// Keep the claim and renew its lease.
    Hold,
    /// The replan job carries the item on: release the claim.
    Handover,
    /// Release the claim; a present incident text is filed on the item first.
    Release { incident: Option<String> },
}

/// The result of one decision.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Step {
    pub state: Replan,
    pub claim: Claim,
    /// Try to enqueue the replan now and feed the outcome back as an event.
    pub enqueue: bool,
}

fn expired(attempts: u64, since: u64, now: u64) -> bool {
    attempts >= MAX_ATTEMPTS || now.saturating_sub(since) >= MAX_HELD_SECS
}

fn release(reason: String) -> Step {
    Step {
        claim: Claim::Release {
            incident: Some(format!("replan not filed, claim released: {reason}")),
        },
        state: Replan::Impossible {
            reason,
            noted: false,
        },
        enqueue: false,
    }
}

/// Decide the state, the claim and whether to try an enqueue, from the saved state and an event.
pub(crate) fn next(state: Option<&Replan>, event: Event, now: u64) -> Step {
    let hold = |state: Replan, enqueue: bool| Step {
        state,
        claim: Claim::Hold,
        enqueue,
    };
    match (state, event) {
        (_, Event::Filed) => Step {
            state: Replan::Filed,
            claim: Claim::Handover,
            enqueue: false,
        },
        (Some(Replan::Filed), _) => Step {
            state: Replan::Filed,
            claim: Claim::Handover,
            enqueue: false,
        },
        (_, Event::Impossible(reason)) => release(reason),
        (Some(Replan::Impossible { reason, noted }), event) => {
            let noted = *noted || event == Event::Noted;
            Step {
                state: Replan::Impossible {
                    reason: reason.clone(),
                    noted,
                },
                claim: Claim::Release {
                    incident: (!noted)
                        .then(|| format!("replan not filed, claim released: {reason}")),
                },
                enqueue: false,
            }
        }
        (None, Event::Due | Event::Noted) => hold(Replan::Wanted { since: now }, true),
        (None, Event::Refused(reason)) => refused(reason, 1, now, now),
        (Some(Replan::Wanted { since }), Event::Due | Event::Noted) => {
            if expired(0, *since, now) {
                release("not filed within the hour".into())
            } else {
                hold(Replan::Wanted { since: *since }, true)
            }
        }
        (Some(Replan::Wanted { since }), Event::Refused(reason)) => refused(reason, 1, *since, now),
        (
            Some(Replan::Failed {
                reason,
                attempts,
                since,
            }),
            Event::Due | Event::Noted,
        ) => {
            if expired(*attempts, *since, now) {
                release(format!("{reason} ({attempts} attempts)"))
            } else {
                hold(
                    Replan::Failed {
                        reason: reason.clone(),
                        attempts: *attempts,
                        since: *since,
                    },
                    true,
                )
            }
        }
        (
            Some(Replan::Failed {
                attempts, since, ..
            }),
            Event::Refused(reason),
        ) => refused(reason, attempts + 1, *since, now),
    }
}

fn refused(reason: String, attempts: u64, since: u64, now: u64) -> Step {
    if expired(attempts, since, now) {
        return release(format!("{reason} ({attempts} attempts)"));
    }
    Step {
        state: Replan::Failed {
            reason,
            attempts,
            since,
        },
        claim: Claim::Hold,
        enqueue: false,
    }
}

/// Read the record of a run; the older `replan` word maps onto the state it meant.
pub(crate) fn read(record: &Value, now: u64) -> Option<Replan> {
    let saved = &record["replan_state"];
    let text = |key: &str| saved[key].as_str().unwrap_or_default().to_owned();
    let number = |key: &str| saved[key].as_u64().unwrap_or(now);
    match saved["state"].as_str() {
        Some("wanted") => Some(Replan::Wanted {
            since: number("since"),
        }),
        Some("filed") => Some(Replan::Filed),
        Some("failed") => Some(Replan::Failed {
            reason: text("reason"),
            attempts: saved["attempts"].as_u64().unwrap_or(1),
            since: number("since"),
        }),
        Some("impossible") => Some(Replan::Impossible {
            reason: text("reason"),
            noted: saved["noted"] == true,
        }),
        _ => match record["replan"].as_str() {
            Some("queued") => Some(Replan::Filed),
            Some("pending") => Some(Replan::Wanted { since: now }),
            _ => None,
        },
    }
}

/// Save the state in the record, with the older `replan` word kept in step for its readers.
pub(crate) fn write(record: &mut Value, state: &Replan) {
    record["replan_state"] = match state {
        Replan::Wanted { since } => json!({"state":"wanted","since":since}),
        Replan::Filed => json!({"state":"filed"}),
        Replan::Failed {
            reason,
            attempts,
            since,
        } => json!({"state":"failed","reason":reason,"attempts":attempts,"since":since}),
        Replan::Impossible { reason, noted } => {
            json!({"state":"impossible","reason":reason,"noted":noted})
        }
    };
    record["replan"] = json!(if *state == Replan::Filed {
        "queued"
    } else {
        "pending"
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 10_000;

    fn failed(attempts: u64, since: u64) -> Replan {
        Replan::Failed {
            reason: "busy".into(),
            attempts,
            since,
        }
    }

    fn impossible(noted: bool) -> Replan {
        Replan::Impossible {
            reason: "no item".into(),
            noted,
        }
    }

    /// Every state times every event, with the expected claim.
    #[test]
    fn every_state_times_every_event() {
        use Claim::{Handover, Hold};
        let incident = |reason: &str| Claim::Release {
            incident: Some(format!("replan not filed, claim released: {reason}")),
        };
        let wanted = Replan::Wanted { since: NOW - 10 };
        let old = Replan::Wanted {
            since: NOW - MAX_HELD_SECS,
        };
        let cases: Vec<(Option<Replan>, Event, Replan, Claim, bool)> = vec![
            (None, Event::Due, Replan::Wanted { since: NOW }, Hold, true),
            (None, Event::Filed, Replan::Filed, Handover, false),
            (
                None,
                Event::Refused("busy".into()),
                failed(1, NOW),
                Hold,
                false,
            ),
            (
                None,
                Event::Impossible("no item".into()),
                impossible(false),
                incident("no item"),
                false,
            ),
            (Some(wanted.clone()), Event::Due, wanted.clone(), Hold, true),
            (
                Some(wanted.clone()),
                Event::Filed,
                Replan::Filed,
                Handover,
                false,
            ),
            (
                Some(wanted.clone()),
                Event::Refused("busy".into()),
                failed(1, NOW - 10),
                Hold,
                false,
            ),
            (
                Some(wanted.clone()),
                Event::Impossible("no item".into()),
                impossible(false),
                incident("no item"),
                false,
            ),
            (
                Some(old),
                Event::Due,
                impossible_with("not filed within the hour"),
                incident("not filed within the hour"),
                false,
            ),
            (
                Some(failed(2, NOW - 10)),
                Event::Due,
                failed(2, NOW - 10),
                Hold,
                true,
            ),
            (
                Some(failed(4, NOW - 10)),
                Event::Refused("busy".into()),
                impossible_with("busy (5 attempts)"),
                incident("busy (5 attempts)"),
                false,
            ),
            (
                Some(failed(2, NOW - 10)),
                Event::Refused("busy".into()),
                failed(3, NOW - 10),
                Hold,
                false,
            ),
            (
                Some(failed(2, NOW - MAX_HELD_SECS)),
                Event::Due,
                impossible_with("busy (2 attempts)"),
                incident("busy (2 attempts)"),
                false,
            ),
            (
                Some(failed(2, NOW - 10)),
                Event::Filed,
                Replan::Filed,
                Handover,
                false,
            ),
            (
                Some(failed(2, NOW - 10)),
                Event::Impossible("no item".into()),
                impossible(false),
                incident("no item"),
                false,
            ),
            (
                Some(Replan::Filed),
                Event::Due,
                Replan::Filed,
                Handover,
                false,
            ),
            (
                Some(Replan::Filed),
                Event::Refused("busy".into()),
                Replan::Filed,
                Handover,
                false,
            ),
            (
                Some(Replan::Filed),
                Event::Impossible("x".into()),
                Replan::Filed,
                Handover,
                false,
            ),
            (
                Some(impossible(false)),
                Event::Due,
                impossible(false),
                incident("no item"),
                false,
            ),
            (
                Some(impossible(false)),
                Event::Noted,
                impossible(true),
                Claim::Release { incident: None },
                false,
            ),
            (
                Some(impossible(true)),
                Event::Due,
                impossible(true),
                Claim::Release { incident: None },
                false,
            ),
            (
                Some(impossible(true)),
                Event::Refused("busy".into()),
                impossible(true),
                Claim::Release { incident: None },
                false,
            ),
            (
                Some(impossible(true)),
                Event::Filed,
                Replan::Filed,
                Handover,
                false,
            ),
        ];
        for (state, event, want, claim, enqueue) in cases {
            let step = next(state.as_ref(), event.clone(), NOW);
            assert_eq!(
                (step.state, step.claim, step.enqueue),
                (want, claim, enqueue),
                "{state:?} + {event:?}"
            );
        }
    }

    fn impossible_with(reason: &str) -> Replan {
        Replan::Impossible {
            reason: reason.into(),
            noted: false,
        }
    }

    #[test]
    fn the_claim_is_never_held_without_end() {
        // Refusals every minute: released at the fifth attempt, with an incident.
        let mut state = None;
        let mut clock = NOW;
        let mut held = 0;
        loop {
            let due = next(state.as_ref(), Event::Due, clock);
            let step = if due.enqueue {
                next(Some(&due.state), Event::Refused("busy".into()), clock)
            } else {
                due
            };
            if matches!(step.claim, Claim::Release { .. }) {
                assert!(matches!(step.claim, Claim::Release { incident: Some(_) }));
                break;
            }
            held += 1;
            assert!(held < MAX_ATTEMPTS, "held past the attempt limit");
            state = Some(step.state);
            clock += 60;
        }
        assert_eq!(held, MAX_ATTEMPTS - 1);
    }

    #[test]
    fn a_crash_between_any_two_steps_replays_to_the_same_end() {
        // The state is saved and read back between every step, as a restart would.
        let mut record = json!({});
        let reload = |record: &Value| read(record, NOW);
        let due = next(reload(&record).as_ref(), Event::Due, NOW);
        write(&mut record, &due.state);
        assert!(due.enqueue && record["replan"] == "pending");
        // crash before the enqueue: the next pass asks for the enqueue again
        let again = next(reload(&record).as_ref(), Event::Due, NOW + 1);
        assert!(again.enqueue && again.claim == Claim::Hold);
        let filed = next(reload(&record).as_ref(), Event::Filed, NOW + 2);
        write(&mut record, &filed.state);
        // crash after the enqueue, before the journal: the record says filed, no second enqueue
        let after = next(reload(&record).as_ref(), Event::Due, NOW + 3);
        assert!(!after.enqueue && after.claim == Claim::Handover);
        assert_eq!(record["replan"], "queued");
    }

    #[test]
    fn the_older_replan_word_maps_onto_a_state() {
        assert_eq!(read(&json!({"replan":"queued"}), NOW), Some(Replan::Filed));
        assert_eq!(
            read(&json!({"replan":"pending"}), NOW),
            Some(Replan::Wanted { since: NOW })
        );
        assert_eq!(read(&json!({}), NOW), None);
        let mut record = json!({});
        write(&mut record, &failed(3, 7));
        assert_eq!(read(&record, NOW), Some(failed(3, 7)));
    }
}
