//! Review admission by provider plan or model, with bounded waits and quota-aware rerouting.
use crate::errors::ToolError;
use serde_json::{json, Value};
use std::{path::Path, path::PathBuf, time::Duration};

#[path = "seat_catalog.rs"]
mod catalog;
#[path = "seat_occupancy.rs"]
mod occupancy;
#[path = "seat_slots.rs"]
mod slots;
use catalog::Policy;

/// A reservation covers the gap between admission and the run record; past this it is stale.
const LOCK_NAME: &str = "admission.lock";
const RESERVATION_TTL: f64 = 120.0;
/// The run-record field that names the reservation a seat was admitted under.
pub(crate) const TOKEN_FIELD: &str = "seat_reservation";

/// Add serving-provider counts to the route's admission evidence.
pub(crate) fn report_usage(plan: &mut Value, records: &[Value]) {
    plan["seat_admission"]["in_use_by_provider"] = json!(slots::provider_usage(records));
}

/// What admission needs from the outside, so the queue can be tested without clocks or a router.
pub(crate) trait Ports {
    fn route(&mut self) -> Result<Value, ToolError>;
    /// Wall-clock seconds: the time written into slot files shared with other processes.
    fn now(&self) -> f64;
    /// Seconds on a clock that never jumps, for the wait budget.
    fn monotonic(&self) -> f64 {
        self.now()
    }
    fn sleep(&mut self, duration: Duration);
}

/// True for the two refusals that send a review seat to the fallback seats.
pub(crate) fn is_queue_refusal(error: &ToolError) -> bool {
    is_rate_limited(error)
        || matches!(error, ToolError::Refused { message, .. }
        if message.starts_with("seat_queue_timeout:"))
}

/// Distinguish a rate limit from a transient full seat reservation.
pub(crate) fn is_rate_limited(error: &ToolError) -> bool {
    matches!(error, ToolError::Refused { message, .. }
        if message.starts_with("seat_leg_limited:"))
}

fn monotonic_clock() -> f64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f64()
}

fn clock() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// Ports for a seat that must stay on the leg it was planned for (one group of a split review): the
/// route never changes, so admission only waits for a slot on that leg.
pub(crate) struct Fixed(pub Value);
impl Ports for Fixed {
    fn route(&mut self) -> Result<Value, ToolError> {
        Ok(self.0.clone())
    }
    fn now(&self) -> f64 {
        clock()
    }
    fn monotonic(&self) -> f64 {
        monotonic_clock()
    }
    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// The production ports: the real clock and the route adapter.
pub(crate) struct Live<'a> {
    pub state: &'a Path,
    pub args: &'a crate::placement::Args,
}
impl Ports for Live<'_> {
    fn route(&mut self) -> Result<Value, ToolError> {
        serde_json::from_str(&crate::placement::route(self.state, self.args)?)
            .map_err(|_| ToolError::Internal("route adapter returned invalid output".into()))
    }
    fn now(&self) -> f64 {
        clock()
    }
    fn monotonic(&self) -> f64 {
        monotonic_clock()
    }
    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// Holds one seat slot until the seat's run record takes over; dropping it frees the slot.
pub(crate) struct Reservation(PathBuf);
impl Reservation {
    /// The name the seat's run record carries (`TOKEN_FIELD`), so the record and the slot are one seat.
    pub(crate) fn token(&self) -> String {
        self.0
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}
impl Reservation {
    /// Leaves the slot in place for the run record that names its token; occupancy finishes it once
    /// that record exists (or after the reservation's time to live).
    pub(crate) fn keep(self) {
        std::mem::forget(self);
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn refused(message: String) -> ToolError {
    ToolError::Refused {
        kind: crate::errors::RefusalKind::Spawn,
        message,
        legs: vec![],
    }
}

/// A slot on `leg` now or a refusal, never a wait: for a run that moves to a later leg on its own.
/// `policy` is the `seat_admission` document of the run's route plan.
pub(crate) fn reserve_now(
    state: &Path,
    leg: &Value,
    policy: &Value,
) -> Result<Option<Reservation>, ToolError> {
    let mut policy = policy.as_object().cloned().unwrap_or_default();
    policy.insert("queue_wait_seconds".into(), json!(0));
    let plan = json!({"first_leg": leg, "legs": [leg], "seat_admission": policy});
    Ok(admit(state, plan.clone(), &mut Fixed(plan))?.1)
}

pub(crate) enum ReviewRoute {
    Single(Value, Option<Reservation>),
    WeakPair,
}

pub(crate) fn automatic_review(args: &crate::placement::Args) -> bool {
    args.get("no_fallthrough") != Some(&json!(true))
        && args.get("leg").is_none_or(Value::is_null)
        && !crate::muse::pinned(args)
        && args.get(crate::seat_fallback::FLAG) != Some(&json!(true))
}

/// Ordinary unpinned f10 reviews never queue behind the preferred smart seat.
pub(crate) fn admit_review_route(
    state: &Path,
    args: &crate::placement::Args,
    plan: Value,
) -> Result<ReviewRoute, ToolError> {
    admit_review_route_with_ports(state, args, plan, &mut Live { state, args })
}

/// Apply single-seat and weak-pair policy to an admitted route and its reroute source.
fn admit_review_route_with_ports(
    state: &Path,
    args: &crate::placement::Args,
    plan: Value,
    ports: &mut impl Ports,
) -> Result<ReviewRoute, ToolError> {
    let no_fallthrough = args.get("no_fallthrough") == Some(&json!(true));
    if automatic_review(args) && !crate::cli_review::policy::preserve_order(&plan) {
        let tags = plan["reasons"].as_array().map_or(&[][..], Vec::as_slice);
        if tags.iter().any(|tag| tag == "smart_review_weak_pair") {
            return Ok(ReviewRoute::WeakPair);
        }
        if tags
            .iter()
            .any(|tag| tag == "smart_review_seat" || tag == "smart_review_muse_seat")
        {
            return match reserve_now(state, &plan["first_leg"], &plan["seat_admission"]) {
                Ok(slot) => Ok(ReviewRoute::Single(plan, slot)),
                Err(error) if is_queue_refusal(&error) => Ok(ReviewRoute::WeakPair),
                Err(error) => Err(error),
            };
        }
    }
    match admit(state, plan, ports) {
        Ok((plan, slot)) => Ok(ReviewRoute::Single(plan, slot)),
        Err(error) if !no_fallthrough && is_queue_refusal(&error) => Ok(ReviewRoute::WeakPair),
        Err(error) => Err(error),
    }
}

/// Take a slot for the routed first leg and use fresh route order after a queue poll.
pub(crate) fn admit<P: Ports>(
    state: &Path,
    mut plan: Value,
    ports: &mut P,
) -> Result<(Value, Option<Reservation>), ToolError> {
    let began = ports.monotonic();
    let mut queued: Option<(String, Value)> = None;
    loop {
        let leg = plan["first_leg"].clone();
        let id = leg["id"].as_str().unwrap_or_default().to_owned();
        if let Some((was, harness)) = &queued {
            if *was != id && leg["harness"] == *harness {
                return Err(refused(format!(
                    "seat_leg_limited: {was} left the route while the seat queued and {id} is the same harness; use the fallback seats"
                )));
            }
        }
        let policy = Policy::from_plan(&plan);
        let Some(bucket) = policy.bucket(&leg) else {
            return Ok((plan, None));
        };
        let (count, slot) = slots::take(
            state,
            &bucket,
            &id,
            ports,
            began,
            policy.wait,
            queued.is_some(),
        )?;
        if let Some(slot) = slot {
            return Ok((plan, Some(slot)));
        }
        let waited = ports.monotonic() - began;
        let limit = bucket.limit;
        if waited >= policy.wait.as_secs_f64() {
            return Err(queue_timeout(&id, count, limit, waited));
        }
        queued = Some((id.clone(), leg["harness"].clone()));
        // Never sleep past the budget: the last poll is the time left.
        let left = Duration::from_secs_f64((policy.wait.as_secs_f64() - waited).max(0.0));
        ports.sleep(policy.poll.min(left));
        // The budget is checked before the route is asked again and after it answers: a seat whose
        // last sleep or whose route call spent the budget is refused, never admitted on what it found.
        let spent = |ports: &mut P| ports.monotonic() - began >= policy.wait.as_secs_f64();
        if spent(ports) {
            return Err(queue_timeout(&id, count, limit, ports.monotonic() - began));
        }
        let routed = ports.route();
        // Expiry comes first: a route that failed after the budget was spent is a timeout, which sends
        // the seat to the fallback, not an error that would end it.
        if spent(ports) {
            return Err(queue_timeout(&id, count, limit, ports.monotonic() - began));
        }
        plan = match routed {
            Ok(plan) => plan,
            // A queued selector can lose its permitted seat while admission is waiting.
            Err(ToolError::Refused {
                kind: crate::errors::RefusalKind::Parameter,
                message,
                ..
            }) if crate::cli_review::selector_unavailable(&message) => {
                return Err(refused(format!(
                    "seat_leg_limited: {id} left the route while the seat queued ({message}); use the fallback seats"
                )));
            }
            Err(error) => return Err(error),
        };
    }
}

fn queue_timeout(id: &str, count: usize, limit: usize, waited: f64) -> ToolError {
    refused(format!(
        "seat_queue_timeout: {id} runs {count} of {limit} seats after {waited:.0}s; use the fallback seats"
    ))
}

#[cfg(test)]
#[path = "seat_admission_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "seat_admission_catalog_tests.rs"]
mod catalog_tests;

/// Inspect existing per-leg reservation fixtures through the same bucket scanner.
#[cfg(test)]
fn occupied(
    state: &Path,
    records: impl IntoIterator<Item = impl std::borrow::Borrow<Value>>,
    id: &str,
    now: f64,
) -> (usize, Vec<PathBuf>) {
    occupancy::occupied(
        state,
        records,
        &catalog::Bucket {
            key: id.into(),
            limit: 1,
            provider: None,
        },
        now,
    )
}
