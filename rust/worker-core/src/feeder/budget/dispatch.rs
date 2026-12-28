use super::*;
use crate::feeder::receipts::{NotSent, Refused};
use std::io;

/// Take the single dispatch grant of the reservation; only then may the spawner run.
/// `may_own` is set when a request for this attempt may have led to a writer.
pub fn dispatch(
    keeper: &dyn Transport,
    state: &Path,
    claims: &BTreeMap<String, u64>,
    status: &str,
    end: Option<Instant>,
    may_own: &mut bool,
) -> io::Result<()> {
    let found = saved(state)
        .into_iter()
        .find(|record| record.members == *claims && record.outcome.is_none());
    if found.as_ref().is_some_and(Attempt::may_run) {
        // Never asked twice: the first request keeps its status path.
        *may_own = true;
        return Err(io::Error::other(
            "start budget dispatch was already requested",
        ));
    }
    let unsent = |reason: String| io::Error::other(NotSent(reason));
    if end.is_some_and(|end| Instant::now() >= end) {
        return Err(unsent("tick_deadline".into()));
    }
    let Some(mut record) = found else {
        // A record nothing can read rules no writer out.
        *may_own = true;
        return Err(io::Error::other(
            "start budget reservation is missing or unreadable",
        ));
    };
    record.status = Some(status.into());
    record.dispatch = Dispatch::Unanswered;
    save(state, &record).map_err(io::Error::other)?;
    let digest = Sha256::digest(status.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let body = json!({"op":"dispatch","attempt":record.attempt,"status":digest,
                      "members":members(claims)});
    let reply = keeper.send(VERB, Some(body), end);
    let (answer, failure) = match reply {
        Ok(reply) if reply["dispatch"] == true => {
            record.dispatch = Dispatch::Granted;
            return save(state, &record).map_err(io::Error::other);
        }
        Ok(reply) => {
            let answer = match reply["reason"].as_str() {
                Some("already_settled") => Dispatch::Unsent,
                Some("already_dispatched") => Dispatch::Granted,
                _ => Dispatch::Unanswered,
            };
            let failure = format!("start budget dispatch not granted: {}", reply["reason"]);
            (answer, failure)
        }
        Err(CallError {
            sent: false,
            fault,
            error,
        }) => {
            record.dispatch = if fault {
                Dispatch::StoppedLocalFault
            } else {
                Dispatch::StoppedCapacity
            };
            let reason = format!("start budget dispatch not sent: {error}");
            record.reason = redacted(&reason);
            // An unwritten stop changes nothing here: unproven, the attempt settles as capacity.
            if let Err(error) = save(state, &record) {
                eprintln!("feeder start budget: {error}");
            }
            return Err(if fault {
                io::Error::other(reason)
            } else {
                unsent(reason)
            });
        }
        Err(CallError { error, .. }) => {
            let failure = format!("start budget dispatch failed: {error}");
            // A refusal code is the Keeper's answer; any other failure leaves the request open.
            let answer = if error.starts_with("item_refused:") {
                // The refusal proves a failed start, so it is stored with the state.
                record.outcome = Some("failure".into());
                record.reason = redacted(&failure);
                Dispatch::Unsent
            } else {
                Dispatch::Unanswered
            };
            (answer, failure)
        }
    };
    record.dispatch = answer;
    *may_own = record.may_run();
    // A failed write must not take the place of the reason the dispatch failed for.
    if let Err(error) = save(state, &record) {
        eprintln!("feeder start budget: {error}");
    }
    // Only a refusal has an outcome by now.
    Err(if record.outcome.is_some() {
        io::Error::other(Refused(failure))
    } else {
        io::Error::other(failure)
    })
}
