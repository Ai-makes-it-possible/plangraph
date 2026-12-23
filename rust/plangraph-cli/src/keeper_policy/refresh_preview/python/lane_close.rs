//! Let Keeper's shared open-lane observation drop lanes that the default branch already holds.
//! The close guards, the waiver close and `show` all read that one function.
use super::{
    batch::{invoke, method},
    MethodCall, MethodDef, Object, Python, Raw, Result,
};
use crate::keeper_policy::lane_classification::{classify, Class};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::BTreeMap, path::PathBuf, ptr};

#[cfg(test)]
#[path = "lane_close_tests.rs"]
mod tests;

static LANES: MethodDef = MethodDef {
    name: c"native_open_lanes".as_ptr(),
    call: MethodCall {
        keywords: open_lanes,
    },
    flags: 0x0001 | 0x0002, // METH_VARARGS | METH_KEYWORDS
    doc: ptr::null(),
};
static CLOSE: MethodDef = method(c"native_close_lanes", close_merged);
const INSTALLED: &str = "_native_lane_classes";

thread_local! {
    /// The classes read for each item by the request running on this thread.
    static SEEN: RefCell<BTreeMap<String, Vec<Value>>> = RefCell::default();
}

impl Python {
    /// Wrap the lane observation and the manual close verb once per interpreter.
    pub(in super::super) fn bind_lane_classification(&self) -> Result<()> {
        let sources = self.module("plangraph.keeper.context_sources")?;
        if !sources.attr_or_none(INSTALLED)?.truth()? {
            let original = sources.attr("open_lanes")?;
            sources.set("open_lanes", &self.scoped_callable(&LANES, &original)?)?;
            let verbs = self
                .module("plangraph.keeper.api_routes")?
                .attr("ROUTER_VERBS")?;
            let name = self.text("close_merged")?;
            let verb = verbs.method("__getitem__", &[&name])?;
            verbs.method(
                "__setitem__",
                &[&name, &self.scoped_callable(&CLOSE, &verb)?],
            )?;
            sources.set(INSTALLED, &self.module("builtins")?.attr("True")?)?;
        }
        Ok(())
    }
}

/// Name each lane and its class on the rows of a finished close pass.
pub(in super::super) fn annotate(report: &mut Value) {
    for list in ["closed", "would_close"] {
        for row in report[list].as_array_mut().into_iter().flatten() {
            let lanes = row["key"].as_str().and_then(take);
            if let Some(lanes) = lanes {
                row["lanes"] = json!(lanes);
            }
        }
    }
}

fn take(key: &str) -> Option<Vec<Value>> {
    SEEN.with(|seen| seen.borrow_mut().remove(key))
}

/// Add the lane classes to the reply of the manual close.
unsafe extern "C" fn close_merged(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let key = args
            .tuple_at(2)?
            .method("get", &[&py.text("key")?])?
            .decode_json::<Value>()?;
        let key = key.as_str().unwrap_or_default();
        take(key);
        let Some(reply) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        if let Some(lanes) = take(key) {
            reply.method("__setitem__", &[&py.text("lanes")?, &py.json(&lanes)?])?;
        }
        Ok(Some(reply))
    })
}

unsafe extern "C" fn open_lanes(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(lanes) = original.forward_keywords(&args, kwargs)? else {
            return Ok(None);
        };
        classified(py, &args, kwargs, lanes).map(Some)
    })
}

/// One branch ref of the item: its name without `refs/...`, its branch name and its head.
struct Lane {
    name: String,
    branch: String,
    tip: String,
}

/// Read one keyword of the wrapped call.
fn keyword<'py>(py: &'py Python, kwargs: Raw, name: &str) -> Result<Option<Object<'py>>> {
    if kwargs.is_null() {
        return Ok(None);
    }
    unsafe { (py.0.incref)(kwargs) };
    let kwargs = py.object(kwargs, "lane keywords")?;
    let value = kwargs.method("get", &[&py.text(name)?])?;
    Ok(Some(value))
}

/// Remove the listed lanes whose every copy is finished. `None` means unknown, as before.
fn classified<'py>(
    py: &'py Python,
    args: &Object<'py>,
    kwargs: Raw,
    lanes: Object<'py>,
) -> Result<Object<'py>> {
    let Some(listed): Option<Vec<String>> = lanes.decode_json()? else {
        return Ok(lanes);
    };
    let (git, project) = (args.tuple_at(0)?, args.tuple_at(1)?);
    let key: String = args.tuple_at(2)?.decode_json()?;
    let sources = py.module("plangraph.keeper.context_sources")?;
    let repo_ref = sources.method("_repo_ref", &[&git, &project])?;
    let repo = repo_ref.tuple_at(0)?;
    let Some(path): Option<String> = repo.decode_json()? else {
        return Ok(lanes);
    };
    let reference: String = repo_ref.tuple_at(1)?.decode_json()?;
    // The snapshot the observation just read, so both answers speak about the same heads.
    let snapshot = sources.method("_refs", &[&git, &repo])?;
    if !snapshot.truth()? {
        return Ok(lanes);
    }
    let names: Vec<String> = snapshot.tuple_at(0)?.decode_json()?;
    let remotes: Vec<String> = py
        .module("builtins")?
        .method("list", &[&snapshot.tuple_at(1)?])?
        .decode_json()?;
    let shas: BTreeMap<String, String> = snapshot.tuple_at(2)?.decode_json()?;
    let head = match keyword(py, kwargs, "head")? {
        Some(head) => head.decode_json::<Option<String>>()?,
        None => None,
    };
    let default = match head {
        Some(head) => Some(head),
        None => sources
            .method(
                "_snapshot_sha",
                &[&git, &repo, &py.text(&reference)?, &snapshot.tuple_at(3)?],
            )?
            .decode_json::<Option<String>>()?,
    };
    let Some(default) = default else {
        return Ok(lanes);
    };
    let frozen = match keyword(py, kwargs, "frozen")? {
        Some(frozen) => frozen.truth()?,
        None => false,
    };
    let slug = key
        .split_once(':')
        .map_or(key.as_str(), |(_, bare)| bare)
        .to_lowercase();
    let mut refs = Vec::new();
    for full in &names {
        let remote = full.strip_prefix("refs/remotes/");
        let Some(name) = remote.or_else(|| full.strip_prefix("refs/heads/")) else {
            continue;
        };
        if !name.to_lowercase().contains(&slug) || reference == name || reference == *full {
            continue;
        }
        let branch = match (remote, name.split_once('/')) {
            (Some(_), Some((prefix, rest))) if remotes.iter().any(|r| r == prefix) => rest,
            _ => name,
        };
        refs.push(Lane {
            name: name.to_owned(),
            branch: branch.to_owned(),
            tip: shas.get(full).cloned().unwrap_or_default(),
        });
    }
    let limit: usize = sources.attr("_LANE_LIMIT")?.decode_json()?;
    let repo_path = PathBuf::from(path);
    let classes: Vec<Class> = py.native(|| {
        refs.iter()
            .map(|lane| classify(&repo_path, &default, &lane.tip, &key, !frozen))
            .collect()
    });
    let (kept, report) = judge(&listed, &refs, &classes, limit);
    SEEN.with(|seen| seen.borrow_mut().insert(key, report));
    match kept {
        Some(kept) if kept == listed => Ok(lanes),
        kept => py.json(&kept),
    }
}

/// Decide which lanes stay open and what the close result says about each ref.
fn judge(
    listed: &[String],
    refs: &[Lane],
    classes: &[Class],
    limit: usize,
) -> (Option<Vec<String>>, Vec<Value>) {
    // A list cut at the limit proves nothing about the rest, so every ref then counts.
    let capped = listed.len() >= limit;
    let open_branches: Vec<&str> = refs
        .iter()
        .filter(|lane| capped || listed.contains(&lane.name))
        .map(|lane| lane.branch.as_str())
        .collect();
    let mut kept: Vec<String> = Vec::new();
    let mut taken = Vec::new();
    let mut unknown = false;
    let mut report = Vec::new();
    for (lane, class) in refs.iter().zip(classes) {
        let counts = open_branches.contains(&lane.branch.as_str());
        let (mut name, proof) = class.names();
        if !counts && *class == Class::Unmerged {
            name = "closed_pr"; // the observation left it out: its pull request is closed
        }
        report.push(json!({"ref": lane.name, "tip": lane.tip, "class": name, "proof": proof}));
        if !counts || class.finished() {
            continue;
        }
        unknown |= *class == Class::Unknown;
        if !taken.contains(&lane.branch) {
            taken.push(lane.branch.clone());
            kept.push(lane.name.clone());
        }
    }
    // A listed name that no ref explains stays as it was.
    kept.extend(
        listed
            .iter()
            .filter(|name| !refs.iter().any(|lane| lane.name == **name))
            .cloned(),
    );
    kept.truncate(limit);
    ((!unknown).then_some(kept), report)
}
