//! Bind the computed GO binding into the Keeper's landing evidence, for preview and apply alike.
use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use crate::landing::{go_close, stored_verdicts};
use serde_json::Value;
use std::{
    path::PathBuf,
    ptr,
    sync::Mutex,
    time::{Duration, Instant},
};

static EVIDENCE: MethodDef = method(c"native_go_binding", evidence);
/// One scan of the run records serves a whole close pass.
static SCAN: Mutex<Option<(Instant, Option<PathBuf>, stored_verdicts::Stored)>> = Mutex::new(None);
const SCAN_AGE: Duration = Duration::from_secs(60);

impl Python {
    /// Put the computed binding behind the store class's landing evidence, once per class. Read
    /// views are copies of the writer, so a method of the class always sees the calling store.
    pub(in super::super) fn install_go_binding(&self, store: &Object<'_>) -> Result<()> {
        let builtins = self.module("builtins")?;
        let class = builtins.method("type", &[store])?;
        let has = |name| {
            builtins
                .method("hasattr", &[&class, &self.text(name)?])?
                .truth()
        };
        if !has("_landing_evidence")? || has("_go_binding_installed")? {
            return Ok(());
        }
        let payload = self.arguments(&[&class.attr("_landing_evidence")?])?;
        let hook = self.module("functools")?.method(
            "partialmethod",
            &[&self.scoped_callable(&EVIDENCE, &payload)?],
        )?;
        class.set("_landing_evidence", &hook)?;
        class.set("_go_binding_installed", &builtins.attr("True")?)
    }
}

/// The stored verdicts of this host, scanned again when the last scan is old.
fn stored() -> stored_verdicts::Stored {
    let state = crate::review::resolve_state_dir(None);
    let mut scan = SCAN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((at, of, stored)) = scan.as_ref() {
        if at.elapsed() < SCAN_AGE && *of == state {
            return stored.clone();
        }
    }
    let stored = stored_verdicts::read(state.as_deref(), None);
    *scan = Some((Instant::now(), state, stored.clone()));
    stored
}

/// Call the store's own assembler, then annotate its answer from commits and stored verdicts.
unsafe extern "C" fn evidence(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, payload, args| {
        let Some(original) = payload
            .tuple_at(0)?
            .forward_keywords(&args, ptr::null_mut())?
        else {
            return Ok(None);
        };
        let (store, item) = (args.tuple_at(0)?, args.tuple_at(1)?);
        let proofs: Vec<Value> = args.tuple_at(2)?.decode_json()?;
        if proofs.iter().all(|proof| proof["lane_merge"] == true) {
            return Ok(Some(original));
        }
        let project = store.method("_merge_project", &[&item])?;
        let git = store.method("_adapter", &[&py.text("git")?])?;
        let checkout: Option<String> = if git.truth()? {
            git.method("repo_path", &[&project])?.decode_json()?
        } else {
            None
        };
        let key: String = py.decode(&item.method("__getitem__", &[&py.text("key")?])?)?;
        let mut evidence: Value = original.decode_json()?;
        go_close::annotate(
            &mut evidence,
            &key,
            &proofs,
            checkout.as_deref().map(std::path::Path::new),
            &stored(),
        );
        Ok(Some(py.json(&evidence)?))
    })
}

#[cfg(all(test, target_os = "linux"))]
#[path = "go_binding_tests.rs"]
mod tests;
