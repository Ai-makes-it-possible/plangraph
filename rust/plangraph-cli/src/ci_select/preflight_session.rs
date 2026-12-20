//! Bind a preflight to its revision and allocate private executable staging.
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use serde_json::{json, Value};

use serde::{Deserialize, Serialize};

pub(super) const BINDING: &str = "PLANGRAPH_PREFLIGHT_BINDING";

pub(super) type Environment = BTreeMap<String, String>;

/// Resolve a home consistently for artifacts, settings and telemetry.
pub(super) fn home<T>(get: impl Fn(&str) -> Option<T>) -> Option<T> {
    get("HOME").or_else(|| get("USERPROFILE"))
}

/// Record the checked revision without acquiring any cleanup resources.
pub(super) fn begin(input: Value) -> Result<Value, String> {
    let (root, base, head, mut environment): (PathBuf, String, String, Environment) =
        serde_json::from_value(input).map_err(|error| error.to_string())?;
    environment.remove(BINDING);
    if has_repository(&root)? {
        let binding = Binding::resolve(BindRequest { root, base, head })?;
        let encoded = serde_json::to_string(&binding).map_err(|error| error.to_string())?;
        environment.insert(BINDING.into(), encoded);
    }
    Ok(json!(environment))
}

/// Open only local metadata. A manifest-only root has no revision to bind.
fn has_repository(root: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(root.join(".git")) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.to_string()),
    }
}

/// Reserve a name for the caller's cleanup list. The build creates it under its lease.
pub(super) fn stage() -> Value {
    let id = pg_worker_core::run::record::new_run_id();
    json!(std::env::temp_dir().join(format!("preflight-build-{id}")))
}

#[derive(Deserialize)]
pub(super) struct BindRequest {
    pub(super) root: PathBuf,
    pub(super) base: String,
    pub(super) head: String,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Binding {
    pub(super) root: PathBuf,
    pub(super) base: Option<String>,
    pub(super) head: Option<String>,
    pub(super) source: Option<(String, String)>,
    pub(super) checkout: Option<String>,
}

impl Binding {
    /// Read refs directly so a compiler does not depend on the test tool's PATH.
    pub(super) fn resolve(input: BindRequest) -> Result<Self, String> {
        let root = input
            .root
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let repo = repository(&root)?;
        // The check families decide whether they can use a missing comparison.
        let spec = revision(&repo, &input.head).ok();
        let head = spec
            .as_ref()
            .and_then(|spec| spec.single())
            .map(|id| id.to_string());
        let source = spec
            .and_then(|spec| spec.into_references().0)
            .map(|mut reference| {
                let name = reference.name().as_bstr().to_string();
                reference
                    .peel_to_commit()
                    .map(|tip| (name, tip.id.to_string()))
            })
            .transpose()
            .map_err(|error| error.to_string())?;
        Ok(Self {
            base: commit(&repo, &input.base).ok(),
            head,
            checkout: commit(&repo, "HEAD").ok(),
            root,
            source,
        })
    }

    /// Standalone manifests need the same target admission, even outside a Git checkout.
    pub(super) fn standalone(root: &Path) -> Result<Self, String> {
        let root = root.canonicalize().map_err(|error| error.to_string())?;
        if has_repository(&root)? {
            return Self::resolve(BindRequest {
                root,
                base: "HEAD".into(),
                head: "HEAD".into(),
            });
        }
        Ok(Self {
            root,
            base: None,
            head: None,
            source: None,
            checkout: None,
        })
    }
}

/// Open the admitted repository independently of a pre-push hook's Git environment.
pub(super) fn repository(root: &Path) -> Result<gix::Repository, String> {
    gix::open_opts(root, gix::open::Options::isolated()).map_err(|error| error.to_string())
}

/// Resolve a single commit revision, including annotated tags and relative expressions.
fn revision<'a>(repo: &'a gix::Repository, input: &str) -> Result<gix::revision::Spec<'a>, String> {
    let expr = format!("{input}^{{commit}}");
    repo.rev_parse(expr.as_str())
        .map_err(|error| format!("preflight could not resolve {input}: {error}"))
}

/// Read the commit ID used for a revision comparison.
pub(super) fn commit(repo: &gix::Repository, input: &str) -> Result<String, String> {
    revision(repo, input)?
        .single()
        .map(|id| id.to_string())
        .ok_or_else(|| format!("preflight revision {input} must identify one commit"))
}
