//! Register the versioned split review sink on the authenticated Keeper daemon.
mod projection;
mod store;

use super::{
    batch::{invoke, method},
    delivery::refused,
    MethodDef, Object, Python, Raw, Result,
};
use crate::keeper_outbox::part_credit::{Request, VERB};
use serde_json::Value;
use std::{
    fs,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

static RECONCILE: MethodDef = method(c"part_review_reconcile", reconcile);
static PROJECT: MethodDef = method(c"part_review_receipts", projection::read);
static CONTEXT: MethodDef = method(c"part_review_context", context);

/// Place both verbs behind the original HTTP authentication and authorization dispatch.
pub(super) fn install(py: &Python, config: &Object<'_>) -> Result<()> {
    let module = py.module("plangraph.keeper.api_routes")?;
    let verbs = module.attr("WRITE_VERBS")?;
    let checked = module.attr("ROLE_CHECKED_VERBS")?;
    for (name, handler) in [
        (VERB, &RECONCILE),
        ("part_review_receipts", &PROJECT),
        ("part_review_context", &CONTEXT),
    ] {
        let key = py.text(name)?;
        checked.method(
            "__setitem__",
            &[&key, &py.scoped_callable(handler, config)?],
        )?;
        verbs.method("add", &[&key])?;
    }
    Ok(())
}

/// Verify the exact scoped dispatcher for admission and delivery.
fn allowed(py: &Python, rule: &Value, principal: &Object<'_>, key: &str) -> Result<bool> {
    let name = py.decode(&principal.attr("name")?)?;
    let projects: Vec<String> = principal.attr("projects")?.decode_json()?;
    Ok(rule["dispatcher"].as_str() == Some(&name)
        && py.decode(&principal.attr("role")?)? == "spawner"
        && key
            .split_once(':')
            .is_some_and(|(project, _)| projects.iter().any(|name| name == project)))
}

/// Validate the service principal before resolving any item or result material.
unsafe extern "C" fn reconcile(config: Raw, args: Raw) -> Raw {
    invoke(config, args, |py, config, args| {
        let config: Value = config.decode_json()?;
        let rule = &config["part_review_reconciliation"];
        let principal = args.tuple_at(1)?;
        let body = args.tuple_at(2)?;
        let request: Request = match body.decode_json() {
            Ok(request) => request,
            Err(_) => return refused(py, "validation", "invalid part reconciliation request"),
        };
        if request.validate().is_err() {
            return refused(
                py,
                "validation",
                "invalid part reconciliation identity or family proof",
            );
        }
        if !allowed(py, rule, &principal, &request.key)? {
            return refused(
                py,
                "forbidden",
                "dispatcher is outside the requested project",
            );
        }
        let Some(root) = rule["proof_root"]
            .as_str()
            .map(Path::new)
            .filter(|root| root.is_absolute())
        else {
            return refused(
                py,
                "unavailable",
                "part reconciliation proof root is unavailable",
            );
        };
        store::apply(py, &args.tuple_at(0)?, &principal, &request, root)
    })
}

/// Pin the current Keeper head, epoch and round using the canonical binding check.
unsafe extern "C" fn context(config: Raw, args: Raw) -> Raw {
    invoke(config, args, |py, config, args| {
        let rule: Value = config.decode_json()?;
        let principal = args.tuple_at(1)?;
        let body: Value = args.tuple_at(2)?.decode_json()?;
        let Some(key) = body["key"]
            .as_str()
            .filter(|key| pg_worker_core::run::record::valid_item_key(key))
        else {
            return refused(py, "validation", "part review context requires an item");
        };
        if !allowed(py, &rule["part_review_reconciliation"], &principal, key)? {
            return refused(
                py,
                "forbidden",
                "dispatcher is outside the requested project",
            );
        }
        let store = args.tuple_at(0)?;
        if store
            .attr("_check_principal")?
            .call_preserving_error(&[&principal], || Ok(()))?
            .is_none()
        {
            return Ok(None);
        }
        let item: Value = store
            .method("_get_or_refuse", &[&py.text(key)?])?
            .decode_json()?;
        let evidence: Vec<Value> = store
            .method("_evidence", &[&py.text(key)?])?
            .decode_json()?;
        let head = evidence
            .iter()
            .rev()
            .find(|row| {
                row["epoch"] == item["epoch"]
                    && row["kind"] == "commit+ci"
                    && (row["verified"] == true || row["verified"] == 1)
            })
            .and_then(|row| row["ref"]["commit"].as_str());
        let Some(head) = head.filter(|head| pg_worker_core::lane_delete::valid_sha(head)) else {
            return refused(py, "conflict", "part review context has no verified head");
        };
        if item["state"] != "in_review" {
            return refused(
                py,
                "conflict",
                "part review context is outside a review round",
            );
        }
        py.json(
            &serde_json::json!({"key":key,"head":head,"epoch":item["epoch"],"round":item["round"]}),
        )
        .map(Some)
    })
}

/// Resolve an exact request against the supervisor's protected roster and membership publication.
fn proved(root: &Path, request: &Request) -> bool {
    let allowed = |metadata: &fs::Metadata| {
        metadata.uid() == unsafe { libc::geteuid() } && metadata.mode() & 0o077 == 0
    };
    if !fs::symlink_metadata(root).is_ok_and(|meta| meta.is_dir() && allowed(&meta)) {
        return false;
    }
    let path = root.join(format!(
        "{}-{}.json",
        request.roster_digest, request.membership_digest
    ));
    let Ok(file) = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    else {
        return false;
    };
    if !file
        .metadata()
        .is_ok_and(|meta| meta.is_file() && allowed(&meta))
    {
        return false;
    }
    let mut bytes = Vec::new();
    if file
        .take(8 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() > 8 * 1024 * 1024
    {
        return false;
    }
    serde_json::from_slice::<Vec<Request>>(&bytes).is_ok_and(|proof| {
        let mut scopes = proof
            .iter()
            .filter(|row| row.receipt_id() == request.receipt_id());
        scopes.next() == Some(request) && scopes.next().is_none()
    })
}
