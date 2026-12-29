//! Bind ordinary spawner lease requests to the run recorded at the claim epoch.
mod items;

use super::super::CLAIM_RUN_ENV;
use super::{
    batch::{invoke, keywords, method},
    delivery::refused,
    MethodDef, Object, Python, Raw, Result,
};
use items::legacy_item;
use pg_worker_core::run::record::{valid_item_key, valid_run_id};
use std::cell::RefCell;

const LEASE_ONLY: &str = "spawner leases authorize claim, renewal and release only";
const RUN_REQUIRED: &str = "spawner lease requests require a valid run_id";
const INVALID_BODY: &str = "expected a JSON object and a string item key when supplied";
const ENABLED_MARKER: &str = "_native_spawner_claims_enabled";
static REQUEST: MethodDef = keywords(c"native_spawner_lease_request", request);
static DENY: MethodDef = method(c"native_spawner_write_refusal", deny);
static ROLE: MethodDef = method(c"native_spawner_lease_role", require_role);
static PREPARE: MethodDef = method(c"native_spawner_lease_preflight", prepare);
static COMMIT: MethodDef = keywords(c"native_spawner_lease_commit", commit);
static APPEND: MethodDef = keywords(c"native_spawner_lease_event", append);
static ACTOR: MethodDef = method(c"native_spawner_claim_actor", actor);
static DECISION: MethodDef = method(c"native_spawner_claim_decision", decision);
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

/// Read the Keeper startup setting. An absent setting leaves the lease right closed.
pub(super) fn enabled(py: &Python, config: &Object<'_>) -> Result<bool> {
    config
        .method(
            "get",
            &[&py.text("spawner_claims_enabled")?, &py.json(&false)?],
        )?
        .decode_json::<bool>()
        .map_err(|_| "spawner_claims_enabled must be a boolean".into())
}

/// Keep the preflight projection inside the existing project and spec checks.
pub(super) fn install_preflight(py: &Python, store: &Object<'_>) -> Result<()> {
    py.bind_method(store, "_prepare_claim", &PREPARE)
}

/// Retain the run fence on existing claims if Keeper restarts with issuance disabled.
pub(super) fn install_lease_fences(py: &Python, store: &Object<'_>) -> Result<()> {
    for name in ["_renew_lease", "_release_claim"] {
        py.bind_method(store, name, &items::LEASE_WRITE)?;
    }
    py.bind_method(store, "_show", &items::SHOW_CLAIM)
}

/// Add run checks at the existing write seams before opening the HTTP listener.
pub(super) fn install(py: &Python, store: &Object<'_>, enabled: bool) -> Result<()> {
    let handler = py.module("plangraph.keeper.api")?.attr("KeeperHandler")?;
    py.bind_method(&handler, "_request_write", &REQUEST)?;
    for (name, hook) in [
        ("_commit_claim", &COMMIT),
        ("_append", &APPEND),
        ("_actor_or_delegate", &ACTOR),
    ] {
        py.bind_method(store, name, hook)?;
    }
    let decision_close = py.module("plangraph.keeper.store_decision_close")?;
    let authorize = py.scoped_callable(&DECISION, &decision_close.attr("_authorize")?)?;
    decision_close.set("_authorize", &authorize)?;
    let require = py.scoped_callable(&ROLE, &store.attr("_require_role")?)?;
    let descriptor = py.module("builtins")?.method("staticmethod", &[&require])?;
    store.set("_require_role", &descriptor)?;
    store.set(ENABLED_MARKER, &py.json(&enabled)?)
}

/// Audit invalid spawner writes and bind the run before replay or dispatch.
unsafe extern "C" fn request(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let principal = args.tuple_at(3)?;
        if !is_spawner(py, &principal)? {
            return original.forward_keywords(&args, kwargs);
        }
        let verb = args.tuple_at(1)?;
        let name = py.decode(&verb)?;
        let Some(kind) = Verb::from_name(&name) else {
            return original.forward_keywords(&args, kwargs);
        };
        let issuing = matches!(kind, Verb::Claim | Verb::ClaimBatch);
        if issuing
            && !args
                .tuple_at(0)?
                .attr("server")?
                .attr("store")?
                .attr_or_none(ENABLED_MARKER)?
                .truth()?
        {
            return original.forward_keywords(&args, kwargs);
        }
        let body = args.tuple_at(2)?;
        let builtins = py.module("builtins")?;
        if !is_dict(&builtins, &body)? {
            return if issuing {
                refuse_write(py, &args, &verb, &principal, "forbidden", RUN_REQUIRED)
            } else {
                original.forward_keywords(&args, kwargs)
            };
        }
        if matches!(kind, Verb::Heartbeat | Verb::Release) {
            let epoch = body.method("get", &[&py.text("epoch")?])?;
            // Match batch heartbeat's exact integer check, including the exclusion of bool.
            if builtins.method("type", &[&epoch])?.value != builtins.attr("int")?.value {
                return refuse_write(
                    py,
                    &args,
                    &verb,
                    &principal,
                    "validation",
                    "epoch must be an integer",
                );
            }
        }
        let raw = body.method("get", &[&py.text("run_id")?])?;
        let run_id = if is_string(&builtins, &raw)? && raw.method("isascii", &[])?.truth()? {
            py.decode(&raw)?
        } else {
            String::new()
        };
        let run_id = if valid_run_id(&run_id) {
            run_id
        } else if issuing {
            return refuse_write(py, &args, &verb, &principal, "forbidden", RUN_REQUIRED);
        } else if kind == Verb::HeartbeatBatch {
            return original.forward_keywords(&args, kwargs);
        } else {
            // Single renewals and releases of legacy claims need no run ID.
            String::new()
        };
        let lease = Lease {
            principal: principal.value as usize,
            verb: kind,
            run_id,
        };
        let _restore = Restore(LEASE.replace(Some(lease)));
        original.forward_keywords(&args, kwargs)
    })
}

/// Audit a refusal inside Store._run using a key safe to pass to the database.
fn refuse_write<'py>(
    py: &'py Python,
    args: &Object<'py>,
    verb: &Object<'py>,
    principal: &Object<'py>,
    code: &str,
    reason: &str,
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
    let (code, message) = if malformed {
        ("validation", INVALID_BODY)
    } else {
        (code, reason)
    };
    let denial = py.arguments(&[&py.text(code)?, &py.text(message)?])?;
    let callback = py.scoped_callable(&DENY, &denial)?;
    args.tuple_at(0)?
        .attr("server")?
        .attr("store")?
        .attr("_run")?
        .call_unprinted(&[principal, verb, &key, &callback], &[])
}

/// Raise the classification inside the Store's audited callback.
unsafe extern "C" fn deny(code: Raw, args: Raw) -> Raw {
    invoke(code, args, |py, denial, _| {
        let code = py.decode(&denial.tuple_at(0)?)?;
        let message = py.decode(&denial.tuple_at(1)?)?;
        refused(py, &code, &message)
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
    if std::env::var_os(CLAIM_RUN_ENV).is_some() {
        let cli = py.module("plangraph.keeper.cli_verbs")?;
        cli.set("write", &py.scoped_callable(&CLIENT, &cli.attr("write")?)?)?;
    }
    Ok(())
}

/// Add the run to the original request before the client sends or fingerprints it.
unsafe extern "C" fn client(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if Verb::from_name(&py.decode(&args.tuple_at(1)?)?).is_some() {
            let run_id = std::env::var(CLAIM_RUN_ENV).map_err(|_| "invalid Keeper claim run ID")?;
            args.tuple_at(2)?
                .method("__setitem__", &[&py.text("run_id")?, &py.text(&run_id)?])?;
        }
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
        let request = lease(&principal);
        if request.is_some() {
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
        let reply = original.forward_keywords(&args, kwargs)?;
        if let (Some(request), Some(reply)) = (request, &reply) {
            reply.method(
                "__setitem__",
                &[&py.text("run_id")?, &py.text(&request.run_id)?],
            )?;
        }
        Ok(reply)
    })
}

/// Keep claimant permissions separate from lease renewal and the normal holder check.
unsafe extern "C" fn actor(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let principal = args.tuple_at(1)?;
        if is_spawner(py, &principal)?
            && !lease(&principal).is_some_and(|request| {
                matches!(request.verb, Verb::Heartbeat | Verb::HeartbeatBatch)
            })
            && !legacy_item(py, &args.tuple_at(0)?, &args.tuple_at(2)?)?
        {
            return Ok(None);
        }
        original.forward_preserving_error(&args, || Ok(()))
    })
}

/// A decision close has its own claimant permission inside its write transaction.
unsafe extern "C" fn decision(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if is_spawner(py, &args.tuple_at(1)?)?
            && !legacy_item(py, &args.tuple_at(0)?, &args.tuple_at(2)?)?
        {
            return Ok(None);
        }
        original.forward_preserving_error(&args, || Ok(()))
    })
}

/// Attach the run to the acquisition and fence writes with independent holder checks.
unsafe extern "C" fn append(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let principal = args.tuple_at(1)?;
        if is_spawner(py, &principal)? {
            let kind = py.decode(&args.tuple_at(3)?)?;
            let store = args.tuple_at(0)?;
            if let Some(request) = lease(&principal).filter(|_| kind == "claimed") {
                args.tuple_at(4)?.method(
                    "__setitem__",
                    &[&py.text("run_id")?, &py.text(&request.run_id)?],
                )?;
            } else if matches!(kind.as_str(), "delegated" | "item_defined" | "run_recorded") {
                let Some(item) = store
                    .attr("_get_or_refuse")?
                    .call_unprinted(&[&args.tuple_at(2)?], &[])?
                else {
                    return Ok(None);
                };
                let allowed = if kind == "run_recorded" {
                    items::legacy_journal(py, &store, &principal, &item)?
                } else {
                    legacy_item(py, &store, &item)?
                };
                if !allowed {
                    return Ok(None);
                }
            }
        }
        original.forward_keywords(&args, kwargs)
    })
}
