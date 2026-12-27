//! Bind ordinary spawner lease requests to the run recorded at the claim epoch.
use super::{
    batch::{invoke, keywords, method},
    claim_activity::{claim_event, previously_claimed},
    delivery::refused,
    MethodDef, Object, Python, Raw, Result,
};
use pg_worker_core::run::record::{valid_item_key, valid_run_id};
use std::cell::RefCell;

const RUN_ENV: &str = "PG_CLAIM_RUN_ID";
const LEASE_ONLY: &str = "spawner leases authorize claim, renewal and release only";
static WRITE: MethodDef = keywords(c"native_spawner_lease_request", write);
static REQUEST: MethodDef = keywords(c"native_spawner_write_gate", request);
static DENY: MethodDef = method(c"native_spawner_write_refusal", deny);
static ROLE: MethodDef = method(c"native_spawner_lease_role", require_role);
static PREPARE: MethodDef = method(c"native_spawner_lease_preflight", prepare);
static COMMIT: MethodDef = keywords(c"native_spawner_lease_commit", commit);
static APPEND: MethodDef = keywords(c"native_spawner_lease_event", append);
static RELEASE: MethodDef = method(c"native_spawner_lease_release", release);
static CLIENT: MethodDef = keywords(c"native_spawner_lease_client", client);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Verb {
    Claim,
    ClaimBatch,
    Heartbeat,
    HeartbeatBatch,
    Release,
}

impl Verb {
    /// Select the ordinary lease routes that accept a run binding.
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "claim" => Self::Claim,
            "claim_batch" => Self::ClaimBatch,
            "heartbeat" => Self::Heartbeat,
            "heartbeat_batch" => Self::HeartbeatBatch,
            "release" => Self::Release,
            _ => return None,
        })
    }
}

#[derive(Clone)]
struct Lease {
    principal: usize,
    verb: Verb,
    run_id: String,
}

thread_local! {
    static LEASE: RefCell<Option<Lease>> = const { RefCell::new(None) };
}

struct Restore(Option<Lease>);

impl Drop for Restore {
    fn drop(&mut self) {
        LEASE.replace(self.0.take());
    }
}

/// Keep the preflight projection inside the existing project and spec checks.
pub(super) fn install_preflight(py: &Python, store: &Object<'_>) -> Result<()> {
    py.bind_method(store, "_prepare_claim", &PREPARE)
}

/// Add run checks at the existing write seams before opening the HTTP listener.
pub(super) fn install(py: &Python, store: &Object<'_>) -> Result<()> {
    let handler = py.module("plangraph.keeper.api")?.attr("KeeperHandler")?;
    py.bind_method(&handler, "_request_write", &REQUEST)?;
    py.bind_method(&handler, "_write", &WRITE)?;
    for (name, hook) in [
        ("_commit_claim", &COMMIT),
        ("_append", &APPEND),
        ("_release_claim", &RELEASE),
    ] {
        py.bind_method(store, name, hook)?;
    }
    let require = py.scoped_callable(&ROLE, &store.attr("_require_role")?)?;
    let descriptor = py.module("builtins")?.method("staticmethod", &[&require])?;
    store.set("_require_role", &descriptor)
}

/// Preserve existing bus, receipt and operational telemetry rights.
fn other_write(name: &str) -> bool {
    matches!(
        name,
        "ack_message"
            | "admit_seat_verdict"
            | "governor_override"
            | "post_message"
            | "record_run"
            | "record_spawn_attempt"
            | "part_review_context"
            | "part_review_receipts"
            | crate::keeper_outbox::part_credit::VERB
    )
}

/// Reject item and lease mutations outside the run-bound verbs before replay or dispatch.
unsafe extern "C" fn request(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let principal = args.tuple_at(3)?;
        let verb = args.tuple_at(1)?;
        let name = py.decode(&verb)?;
        if is_spawner(py, &principal)? && Verb::from_name(&name).is_none() && !other_write(&name) {
            return refuse_write(py, &args, &verb, &principal);
        }
        original.forward_keywords(&args, kwargs)
    })
}

/// Audit a refusal inside Store._run using a key safe to pass to the database.
fn refuse_write<'py>(
    py: &'py Python,
    args: &Object<'py>,
    verb: &Object<'py>,
    principal: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let body = args.tuple_at(2)?;
    let builtins = py.module("builtins")?;
    let none = builtins.attr("None")?;
    let mut key = none.owned();
    let mut malformed = !is_dict(&builtins, &body)?;
    if !malformed {
        let value = body.method("get", &[&py.text("key")?])?;
        let value = if value.value == none.value {
            body.method("get", &[&py.text("card")?])?
        } else {
            value
        };
        if value.value != none.value {
            malformed = !is_string(&builtins, &value)?;
            if !malformed
                && value.method("isascii", &[])?.truth()?
                && valid_item_key(&py.decode(&value)?)
            {
                key = value;
            }
        }
    }
    let denial = py.text(if malformed { "validation" } else { "forbidden" })?;
    let callback = py.scoped_callable(&DENY, &denial)?;
    args.tuple_at(0)?
        .attr("server")?
        .attr("store")?
        .attr("_run")?
        .call_unprinted(&[principal, verb, &key, &callback], &[])
}

/// Raise the classification inside the Store's audited callback.
unsafe extern "C" fn deny(code: Raw, args: Raw) -> Raw {
    invoke(code, args, |py, code, _| {
        let code = py.decode(&code)?;
        let message = if code == "validation" {
            "expected a JSON object and a string item key when supplied"
        } else {
            LEASE_ONLY
        };
        refused(py, &code, message)
    })
}

/// Check the JSON body shape using the same type rule as Keeper.
fn is_dict(builtins: &Object<'_>, body: &Object<'_>) -> Result<bool> {
    builtins
        .method("isinstance", &[body, &builtins.attr("dict")?])?
        .truth()
}

/// Check a Python JSON string before extracting it as Rust text.
fn is_string(builtins: &Object<'_>, value: &Object<'_>) -> Result<bool> {
    builtins
        .method("isinstance", &[value, &builtins.attr("str")?])?
        .truth()
}

/// Carry the explicit launch run through the native Keeper CLI's existing transport.
pub(super) fn install_client(py: &Python) -> Result<()> {
    if std::env::var_os(RUN_ENV).is_some() {
        let cli = py.module("plangraph.keeper.cli_verbs")?;
        cli.set("write", &py.scoped_callable(&CLIENT, &cli.attr("write")?)?)?;
    }
    Ok(())
}

/// Add the run to the original request before the client sends or fingerprints it.
unsafe extern "C" fn client(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if Verb::from_name(&py.decode(&args.tuple_at(1)?)?).is_some() {
            let run_id = std::env::var(RUN_ENV).map_err(|_| "invalid Keeper claim run ID")?;
            args.tuple_at(2)?
                .method("__setitem__", &[&py.text("run_id")?, &py.text(&run_id)?])?;
        }
        original.forward_keywords(&args, kwargs)
    })
}

/// Scope the run to one authenticated request after the idempotency replay check.
unsafe extern "C" fn write(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let verb = args.tuple_at(1)?;
        let name = py.decode(&verb)?;
        let principal = args.tuple_at(3)?;
        let lease = if is_spawner(py, &principal)? {
            if let Some(verb) = Verb::from_name(&name) {
                let body = args.tuple_at(2)?;
                let builtins = py.module("builtins")?;
                if !is_dict(&builtins, &body)? {
                    return original.forward_keywords(&args, kwargs);
                }
                let raw = body.method("get", &[&py.text("run_id")?])?;
                let run_id =
                    if is_string(&builtins, &raw)? && raw.method("isascii", &[])?.truth()? {
                        py.decode(&raw)?
                    } else {
                        String::new()
                    };
                if !valid_run_id(&run_id) {
                    return refused(
                        py,
                        "forbidden",
                        "spawner lease requests require a valid run_id",
                    );
                }
                Some(Lease {
                    principal: principal.value as usize,
                    verb,
                    run_id,
                })
            } else if other_write(&name) {
                None
            } else {
                return refuse_write(py, &args, &verb, &principal);
            }
        } else {
            None
        };
        let _restore = Restore(LEASE.replace(lease));
        original.forward_keywords(&args, kwargs)
    })
}

/// Identify a login with the spawner role using Keeper's authenticated principal.
fn is_spawner(py: &Python, principal: &Object<'_>) -> Result<bool> {
    let role = principal.attr_or_none("role")?;
    py.module("operator")?
        .method("eq", &[&role, &py.text("spawner")?])?
        .truth()
}

/// Use a request's binding only for the exact principal that entered the route.
fn lease(principal: &Object<'_>) -> Option<Lease> {
    LEASE.with_borrow(|lease| {
        lease
            .as_ref()
            .filter(|value| value.principal == principal.value as usize)
            .cloned()
    })
}

/// Admit the spawner only at the existing claim or batch renewal role gate.
unsafe extern "C" fn require_role(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let principal = args.tuple_at(0)?;
        let roles: &[&str] = match lease(&principal).map(|request| request.verb) {
            Some(Verb::Claim) => &["l1", "worker", "phase-worker"],
            Some(Verb::ClaimBatch | Verb::HeartbeatBatch) => &["l1", "worker"],
            _ => return original.forward_preserving_error(&args, || Ok(())),
        };
        let mut allowed = vec![principal.owned()];
        for role in roles {
            allowed.push(py.text(role)?);
        }
        if args
            .method(
                "__eq__",
                &[&py.arguments(&allowed.iter().collect::<Vec<_>>())?],
            )?
            .truth()?
        {
            return Ok(Some(py.module("builtins")?.attr("None")?));
        }
        original.forward_preserving_error(&args, || Ok(()))
    })
}

/// Use the worker's project and staleness checks during read-only claim preflight.
unsafe extern "C" fn prepare(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let principal = args.tuple_at(1)?;
        if lease(&principal).is_none() {
            return original.forward_preserving_error(&args, || Ok(()));
        }
        let worker = py
            .module("dataclasses")?
            .attr("replace")?
            .call(&[&principal], &[("role", &py.text("worker")?)])?;
        original.call_preserving_error(
            &[
                &args.tuple_at(0)?,
                &worker,
                &args.tuple_at(2)?,
                &args.tuple_at(3)?,
                &args.tuple_at(4)?,
            ],
            || Ok(()),
        )
    })
}

/// Recheck the project in the transaction using the authenticated principal.
unsafe extern "C" fn commit(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let principal = args.tuple_at(1)?;
        if lease(&principal).is_some() {
            let store = args.tuple_at(0)?;
            let key = args.tuple_at(2)?;
            let Some(item) = store.attr("_get_or_refuse")?.call_unprinted(&[&key], &[])? else {
                return Ok(None);
            };
            let project = item.method("__getitem__", &[&py.text("project")?])?;
            if store
                .attr("_require_project")?
                .call_unprinted(&[&principal, &project], &[])?
                .is_none()
            {
                return Ok(None);
            }
        }
        original.forward_keywords(&args, kwargs)
    })
}

/// Check earlier use and attach the run to the event before the hash and insert.
unsafe extern "C" fn append(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let principal = args.tuple_at(1)?;
        if is_spawner(py, &principal)? {
            let kind = py.decode(&args.tuple_at(3)?)?;
            let store = args.tuple_at(0)?;
            if let Some(request) = lease(&principal).filter(|_| kind == "claimed") {
                let key = py.decode(&args.tuple_at(2)?)?;
                let Some(retired) = previously_claimed(py, &store, &key, &request.run_id)? else {
                    return Ok(None);
                };
                if retired {
                    return refused(
                        py,
                        "conflict",
                        &format!("{key}: this run already held a claim"),
                    );
                }
                args.tuple_at(4)?.method(
                    "__setitem__",
                    &[&py.text("run_id")?, &py.text(&request.run_id)?],
                )?;
            } else if kind == "run_recorded" {
                // The established completion sink may still journal runs on handed-over claims.
                let Some(item) = store
                    .attr("_get_or_refuse")?
                    .call_unprinted(&[&args.tuple_at(2)?], &[])?
                else {
                    return Ok(None);
                };
                if !legacy_item(py, &store, &item)? {
                    return Ok(None);
                }
            }
        }
        original.forward_keywords(&args, kwargs)
    })
}

/// Keep the independently authorized legacy sinks from changing a run-bound item.
pub(super) fn legacy_item(py: &Python, store: &Object<'_>, item: &Object<'_>) -> Result<bool> {
    match claim_event(py, store, &item.decode_json()?)? {
        Some(None) => Ok(true),
        Some(Some(_)) => {
            refused(py, "forbidden", LEASE_ONLY)?;
            Ok(false)
        }
        None => Ok(false),
    }
}

/// Check the current epoch before the existing release mutation.
unsafe extern "C" fn release(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if !check(
            py,
            &args.tuple_at(0)?,
            &args.tuple_at(1)?,
            &args.tuple_at(2)?,
        )? {
            return Ok(None);
        }
        original.forward_preserving_error(&args, || Ok(()))
    })
}

/// Confirm the login and run against the current epoch inside the caller's transaction.
pub(super) fn check(
    py: &Python,
    store: &Object<'_>,
    principal: &Object<'_>,
    item: &Object<'_>,
) -> Result<bool> {
    if !is_spawner(py, principal)? {
        return Ok(true);
    }
    let claim: crate::keeper_policy::claim_activity::Claim = item.decode_json()?;
    if let Some(request) = lease(principal) {
        let name = py.decode(&principal.attr("name")?)?;
        if claim.claimed_by.as_deref() == Some(name.as_str()) {
            let Some(recorded) = claim_event(py, store, &claim)? else {
                return Ok(false);
            };
            if recorded.as_deref() == Some(request.run_id.as_str()) {
                return Ok(true);
            }
        }
    }
    refused(
        py,
        "forbidden",
        &format!("{}: run_id does not own this claim epoch", claim.key),
    )?;
    Ok(false)
}
