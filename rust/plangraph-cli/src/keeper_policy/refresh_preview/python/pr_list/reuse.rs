//! Throttle only the hosted inventory used to build Keeper's work index.
use super::super::{
    batch::{invoke, keywords},
    MethodDef, Object, Python, Raw, Result,
};
use serde_json::Value;
use std::{
    cell::Cell,
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};

static RUN: MethodDef = keywords(c"native_open_pr_list", list);
type Entry = (Instant, Option<Listing>);
static LISTS: Mutex<BTreeMap<String, Entry>> = Mutex::new(BTreeMap::new());
thread_local! { static REUSED: Cell<Option<Reuse>> = const { Cell::new(None) }; }

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::keeper_policy::refresh_preview) enum Reuse {
    Listed,
    Empty,
}

#[derive(Clone)]
enum Listing {
    Empty,
    Open(String),
}

/// Identify a reused inventory whose absence claims must stay unverified.
pub(in crate::keeper_policy::refresh_preview) fn take_reuse() -> Option<Reuse> {
    REUSED.take()
}
const TTL: Duration = Duration::from_secs(60);

/// Copy the function's globals so only the detached scan uses the throttled subprocess.
pub(in crate::keeper_policy::refresh_preview) fn work_index<'py>(
    py: &'py Python,
    original: &Object<'py>,
) -> Result<Object<'py>> {
    let types = py.module("types")?;
    let globals = original.attr("__globals__")?.method("copy", &[])?;
    let subprocess = py.module("subprocess")?;
    let proxy = types.attr("SimpleNamespace")?.call(
        &[],
        &[
            ("run", &runner(py)?),
            ("TimeoutExpired", &subprocess.attr("TimeoutExpired")?),
        ],
    )?;
    globals.method("__setitem__", &[&py.text("subprocess")?, &proxy])?;
    let read = types.method("FunctionType", &[&original.attr("__code__")?, &globals])?;
    read.set("__kwdefaults__", &original.attr("__kwdefaults__")?)?;
    Ok(read)
}

/// Bind the current subprocess adapter, including fixture adapters.
pub(super) fn runner(py: &Python) -> Result<Object<'_>> {
    py.scoped_callable(&RUN, &py.module("subprocess")?.attr("run")?)
}

/// Resolve the repository across checkouts using its GitHub origin.
fn identity(cwd: &str) -> String {
    use crate::ci_watch::github::{command, repository};
    command("git", &["-C", cwd, "remote", "get-url", "origin"])
        .and_then(|origin| repository(&origin))
        .map(|repo| repo.to_ascii_lowercase())
        .unwrap_or_else(|_| cwd.to_owned())
}

/// Reuse a validated response without changing Git fetches or using absence as merge evidence.
unsafe extern "C" fn list(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if kwargs.is_null() {
            return original.forward_keywords(&args, kwargs);
        }
        let key = py.text("cwd")?;
        let cwd = unsafe { (py.0.dict_item)(kwargs, key.value) };
        if cwd.is_null() {
            return original.forward_keywords(&args, kwargs);
        }
        unsafe { (py.0.incref)(cwd) };
        let cwd = py.object(cwd, "open PR cwd")?;
        let cwd = py.module("os")?.method("fsdecode", &[&cwd])?;
        let repo = identity(&py.decode(&cwd)?);
        let started = Instant::now();
        let prior = {
            let mut lists = LISTS.lock().unwrap();
            lists.retain(|_, (at, _)| started.saturating_duration_since(*at) < TTL);
            match lists.get(&repo) {
                Some((_, answer)) => Some(answer.clone()),
                None => {
                    lists.insert(repo.clone(), (started, None));
                    None
                }
            }
        };
        if let Some(prior) = prior {
            let stdout = match prior {
                Some(Listing::Open(stdout)) => {
                    REUSED.set(Some(Reuse::Listed));
                    Some(stdout)
                }
                Some(Listing::Empty) => {
                    REUSED.set(Some(Reuse::Empty));
                    None
                }
                None => None,
            };
            return py
                .module("types")?
                .attr("SimpleNamespace")?
                .call(
                    &[],
                    &[
                        ("returncode", &py.int(stdout.is_none().into())?),
                        ("stdout", &py.text(stdout.as_deref().unwrap_or_default())?),
                    ],
                )
                .map(Some);
        }

        let Some(result) = original.forward_keywords(&args, kwargs)? else {
            return Ok(None);
        };
        if result.attr("returncode")?.decode_json::<i32>()? == 0 {
            let stdout = py.decode(&result.attr("stdout")?)?;
            let listing = inventory(stdout);
            if let Some(entry) = LISTS
                .lock()
                .unwrap()
                .get_mut(&repo)
                .filter(|row| row.0 == started)
            {
                entry.1 = listing;
            }
        }
        Ok(Some(result))
    })
}

/// Cache only a whole inventory with valid, unique PR identities.
fn inventory(stdout: String) -> Option<Listing> {
    let rows = serde_json::from_str::<Vec<Value>>(&stdout).ok()?;
    let mut ids = std::collections::BTreeSet::new();
    let complete = rows.len() < 10_000
        && rows.iter().all(|row| {
            row["number"]
                .as_u64()
                .is_some_and(|id| id > 0 && ids.insert(id))
                && row["headRefOid"].as_str().is_some_and(|head| {
                    use crate::land::chain::lowercase_hex;
                    lowercase_hex(head, 40) || lowercase_hex(head, 64)
                })
        });
    complete.then_some(if rows.is_empty() {
        Listing::Empty
    } else {
        Listing::Open(stdout)
    })
}

/// Advance the fixture's inventory past its production lifetime.
#[cfg(test)]
pub(super) fn expire() {
    LISTS.lock().unwrap().clear();
}
