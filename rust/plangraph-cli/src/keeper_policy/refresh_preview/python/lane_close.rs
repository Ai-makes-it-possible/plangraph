//! Let Keeper's shared open-lane observation drop lanes that the default branch already holds.
//! The close guards, the waiver close and `show` all read that one function.
use super::{
    batch::{invoke, method},
    MethodCall, MethodDef, Object, Python, Raw, Result,
};
use crate::keeper_policy::{
    lane_classification::{classify, prove, Class},
    merge_refresh::valid_ref,
};
use serde_json::{json, Map, Value};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    ptr,
    time::Instant,
};

#[path = "lane_close_heads.rs"]
mod heads;
use heads::{closed_heads, resolve_closed};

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

/// Name each lane and its class in a finished close pass. A row that is an object carries its
/// lanes; rows that are bare item keys keep their shape and are named in `closed_lanes`.
pub(in super::super) fn annotate(report: &mut Value) {
    let mut bare = Map::new();
    for list in ["closed", "would_close"] {
        for row in report[list].as_array_mut().into_iter().flatten() {
            if let Some(key) = row.as_str() {
                if let Some(lanes) = take(key) {
                    bare.insert(key.to_owned(), json!(lanes));
                }
            } else if let Some(lanes) = row["key"].as_str().and_then(take) {
                row["lanes"] = json!(lanes);
            }
        }
    }
    if !bare.is_empty() {
        report["closed_lanes"] = Value::Object(bare);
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
        observe(py, &original, &args, kwargs)
    })
}

/// One branch ref of the item: its name without `refs/...`, its branch name and its head.
struct Lane {
    name: String,
    branch: String,
    tip: String,
}

/// The branch refs of one repository as the shared observation listed them.
pub(in super::super) struct Refs<'a> {
    pub(in super::super) names: &'a [String],
    pub(in super::super) remotes: &'a BTreeSet<String>,
    pub(in super::super) shas: &'a BTreeMap<String, String>,
    pub(in super::super) reference: &'a str,
}

/// The id part of an item key, which its lane names carry.
fn slug(key: &str) -> String {
    key.split_once(':')
        .map_or(key, |(_, bare)| bare)
        .to_lowercase()
}

/// The refs that carry the item's id, selected as the shared observation selects them.
fn item_lanes(refs: &Refs<'_>, key: &str) -> Vec<Lane> {
    let slug = slug(key);
    let mut lanes = Vec::new();
    // The shared observation skips a ref outside this grammar.
    for full in refs.names.iter().filter(|full| valid_ref(full)) {
        let remote = full.strip_prefix("refs/remotes/");
        let Some(name) = remote.or_else(|| full.strip_prefix("refs/heads/")) else {
            continue;
        };
        if !name.to_lowercase().contains(&slug) || refs.reference == name || refs.reference == full
        {
            continue;
        }
        let branch = match (remote, name.split_once('/')) {
            (Some(_), Some((prefix, rest))) if refs.remotes.contains(prefix) => rest,
            _ => name,
        };
        lanes.push(Lane {
            name: name.to_owned(),
            branch: branch.to_owned(),
            tip: refs.shas.get(full).cloned().unwrap_or_default(),
        });
    }
    lanes
}

/// Prove the content of the items' lanes while the refresh may read, so that the frozen close
/// after a restart or a default branch change finds the proof for these exact heads.
pub(in super::super) fn prove_items(
    repo: &Path,
    refs: &Refs<'_>,
    default: &str,
    keys: &[&str],
    deadline: Instant,
) {
    let heads: Vec<_> = keys
        .iter()
        .flat_map(|key| {
            item_lanes(refs, key)
                .into_iter()
                .map(|lane| (lane.tip, (*key).to_owned()))
        })
        .collect();
    if !heads.is_empty() {
        prove(repo, default, &heads, deadline);
    }
}

/// Read one keyword of the wrapped call.
fn keyword<'py>(py: &'py Python, options: &Object<'py>, name: &str) -> Result<Option<Object<'py>>> {
    let value = options.method("get", &[&py.text(name)?])?;
    let none = py.module("builtins")?.attr("None")?;
    Ok((value.value != none.value).then_some(value))
}

#[derive(Eq, PartialEq)]
struct Heads {
    names: Vec<String>,
    remotes: BTreeSet<String>,
    shas: BTreeMap<String, String>,
}

/// The observation's ref snapshot, with its cache of resolved names.
fn snapshot<'py>(
    py: &'py Python,
    sources: &Object<'py>,
    git: &Object<'py>,
    repo: &Object<'py>,
    fresh: bool,
) -> Result<Option<(Heads, Object<'py>)>> {
    let snapshot = sources.method("_refs", &[git, repo, &py.json(&fresh)?])?;
    if !snapshot.truth()? {
        return Ok(None);
    }
    let remotes = py
        .module("builtins")?
        .method("list", &[&snapshot.tuple_at(1)?])?;
    let heads = Heads {
        names: snapshot.tuple_at(0)?.decode_json()?,
        remotes: remotes.decode_json()?,
        shas: snapshot.tuple_at(2)?.decode_json()?,
    };
    Ok(Some((heads, snapshot.tuple_at(3)?)))
}

/// Run the observation and remove the listed lanes whose every copy is finished. `None` stays
/// unknown unless Git alone proves every lane of the item finished.
fn observe<'py>(
    py: &'py Python,
    original: &Object<'py>,
    args: &Object<'py>,
    kwargs: Raw,
) -> Result<Option<Object<'py>>> {
    let (git, project) = (args.tuple_at(0)?, args.tuple_at(1)?);
    let key: String = args.tuple_at(2)?.decode_json()?;
    let sources = py.module("plangraph.keeper.context_sources")?;
    let repo_ref = sources.method("_repo_ref", &[&git, &project])?;
    let repo = repo_ref.tuple_at(0)?;
    let path: Option<String> = repo.decode_json()?;
    let Some(path) = path.filter(|_| !slug(&key).is_empty()) else {
        return original.forward_keywords(args, kwargs);
    };
    let reference: String = repo_ref.tuple_at(1)?.decode_json()?;
    let options = py.dict()?;
    if !kwargs.is_null() {
        unsafe { (py.0.incref)(kwargs) };
        options.method("update", &[&py.object(kwargs, "lane keywords")?])?;
    }
    let frozen = match keyword(py, &options, "frozen")? {
        Some(frozen) => frozen.truth()?,
        None => false,
    };
    let head = match keyword(py, &options, "head")? {
        Some(head) => Some(head.decode_json::<String>()?),
        None => None,
    };
    // A close decision names its default commit or is frozen: it reads the current heads.
    let pinned = frozen || head.is_some();
    let unknown = || py.json(&Value::Null).map(Some);
    let asked: usize = py
        .module("builtins")?
        .method("len", &[args])?
        .decode_json()?;
    let fresh = match keyword(py, &options, "fresh")? {
        Some(fresh) => fresh.truth()?,
        None => asked > 3 && args.tuple_at(3)?.truth()?,
    };
    let Some((before, _)) = snapshot(py, &sources, &git, &repo, pinned || fresh)? else {
        // Without the current heads a close must not fall back to a cached listing.
        return if pinned {
            unknown()
        } else {
            original.forward_keywords(args, kwargs)
        };
    };
    // The observation records here which branch heads have a verified closed pull request.
    let cache = match keyword(py, &options, "cache")? {
        Some(cache) => cache,
        None => py.dict()?,
    };
    options.method("__setitem__", &[&py.text("cache")?, &cache])?;
    let Some(lanes) = original.forward_keywords(args, options.value)? else {
        return Ok(None);
    };
    let Some((mut heads, resolved)) = snapshot(py, &sources, &git, &repo, false)? else {
        return unknown();
    };
    if heads != before {
        return unknown(); // the two answers would speak about different heads
    }
    let default = match head {
        Some(head) => Some(head),
        None => sources
            .method(
                "_snapshot_sha",
                &[&git, &repo, &py.text(&reference)?, &resolved],
            )?
            .decode_json::<Option<String>>()?,
    };
    let Some(default) = default else {
        return Ok(Some(lanes));
    };
    let listed: Option<Vec<String>> = lanes.decode_json()?;
    let excluded = closed_heads(py, &cache, &path)?;
    let unlisted = heads.names.iter().filter(|full| {
        full.to_lowercase().contains(&slug(&key)) && !heads.shas.contains_key(*full)
    });
    let found = resolve_closed(py, &sources, (&git, &repo, &resolved), unlisted, &excluded)?;
    heads.shas.extend(found);
    let refs = item_lanes(
        &Refs {
            names: &heads.names,
            remotes: &heads.remotes,
            shas: &heads.shas,
            reference: &reference,
        },
        &key,
    );
    let limit: usize = sources.attr("_LANE_LIMIT")?.decode_json()?;
    let repo_path = PathBuf::from(path);
    let classes: Vec<Class> = py.native(|| {
        refs.iter()
            .map(|lane| classify(&repo_path, &default, &lane.tip, &key, !frozen))
            .collect()
    });
    let (mut kept, report) = judge(
        listed.as_deref().unwrap_or_default(),
        &refs,
        &classes,
        &excluded,
        limit,
    );
    if listed.is_none() {
        // The forge or Git gave no answer: only a proof about every lane replaces it.
        kept = kept.filter(|open| open.is_empty() && !refs.is_empty());
    }
    SEEN.with(|seen| seen.borrow_mut().insert(key, report));
    if kept == listed {
        return Ok(Some(lanes));
    }
    py.json(&kept).map(Some)
}

/// Decide which lanes stay open and what the close result says about each ref.
fn judge(
    listed: &[String],
    refs: &[Lane],
    classes: &[Class],
    closed: &BTreeSet<(String, String)>,
    limit: usize,
) -> (Option<Vec<String>>, Vec<Value>) {
    let mut kept: Vec<String> = Vec::new();
    let mut taken = Vec::new();
    let mut unknown = false;
    let mut report = Vec::new();
    for (lane, class) in refs.iter().zip(classes) {
        // Every ref counts unless the pull request of exactly this head is verified closed: also a
        // lane that the list leaves out or cuts at its limit, and a copy at a different head.
        let counts = !closed.contains(&(lane.branch.clone(), lane.tip.clone()))
            || listed.contains(&lane.name);
        let (mut name, proof) = class.names();
        if !counts && !class.finished() {
            name = "closed_pr";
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
