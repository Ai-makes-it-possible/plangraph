//! The configured protected log used by import and startup verification.
use super::{within, Beside, Object, Python, Result, FETCH_FAILED, TRACKING_MAIN, UNREAD};
use crate::{atomic, decision_ledger, land::finish_row::DECISIONS_LOG};
use std::{fs, path::PathBuf};

/// Only Keeper startup can use a previously fetched proof.
#[derive(Clone, Copy)]
pub(in crate::keeper_policy::refresh_preview) enum ProofMode {
    Import,
    Startup,
}

/// A pinned protected blob and the facts needed to accept it.
pub(in crate::keeper_policy::refresh_preview) struct Proof {
    pub head: String,
    pub log: String,
    pub cached: bool,
    pub reservation_floor: u64,
}

/// Resolve only the Keeper's configured clone and fetch before accepting import bytes.
pub(in crate::keeper_policy::refresh_preview) fn configured_origin(
    py: &Python,
    cfg: &Object<'_>,
    mode: ProofMode,
) -> Result<std::result::Result<Proof, String>> {
    let adapter = py
        .module("plangraph.keeper.config")?
        .method("verifier_context", &[cfg])?
        .attr("decisions")?;
    let path = adapter.attr("_path")?;
    let path = py.decode(&py.module("builtins")?.method("str", &[&path])?)?;
    if !std::path::Path::new(&path).ends_with(DECISIONS_LOG) {
        return Ok(Err(
            "decisions_file must name router/docs/decisions-log.md".into()
        ));
    }
    let timing = py.module("plangraph.keeper.timing")?;
    let limit = timing.method("io_timeout", &[&adapter.attr("_read_timeout_s")?])?;
    let startup = matches!(mode, ProofMode::Startup);
    let seconds = limit.decode_json::<f64>()?;
    within(py, &limit, |over| {
        let at = Beside::configured(py, &adapter, true)?;
        let Some(origin) = at.git(&["remote", "get-url", "origin"], 5.0)? else {
            return Ok(Err(UNREAD.into()));
        };
        let origin = decision_ledger::digest(py.decode(&origin)?.trim_end().as_bytes());
        let fetch_limit = if startup { seconds / 2.0 } else { seconds }.min(60.0);
        let (head, cached) = match at.fetch_tip(fetch_limit)? {
            Ok(head) => (head, false),
            Err(FETCH_FAILED) if startup => {
                // A reachable origin can report a removed ref or a local fetch failure.
                if at
                    .git(&["ls-remote", "origin", "refs/heads/main"], seconds / 4.0)?
                    .is_some()
                {
                    return Ok(Err(UNREAD.into()));
                }
                let Some(head) = at.cached_tip(&origin)? else {
                    return Ok(Err(
                        "DecisionsFetchFailed and no matching last fetched tip".into()
                    ));
                };
                (head, true)
            }
            Err(reason) => return Ok(Err(reason.into())),
        };
        let Some(text) = at.blob(&head)? else {
            return Ok(Err(UNREAD.into()));
        };
        let text = py.decode(&text)?;
        if decision_ledger::log_text(text.as_bytes()).is_err() {
            return Ok(Err(UNREAD.into()));
        }
        if let Err(reason) = decision_ledger::DecisionLog::parse(&text) {
            return Ok(Err(reason));
        }
        if !cached {
            at.remember_tip(&origin, &head)?;
        }
        let reservation_floor = if matches!(mode, ProofMode::Import) {
            let Some(refs) = at.git(
                &["ls-remote", "--refs", "origin", "refs/decision-ids/*"],
                5.0,
            )?
            else {
                return Ok(Err("cannot read remote decision reservations".into()));
            };
            decision_ledger::transfer::reservation_floor(&py.decode(&refs)?)?
        } else {
            1
        };
        Ok(if over()? {
            Err(UNREAD.into())
        } else {
            Ok(Proof {
                head,
                log: text,
                cached,
                reservation_floor,
            })
        })
    })
}

impl Beside<'_> {
    /// Locate this clone's proof cache without relying on the daemon's working directory.
    fn cache_path(&self) -> Result<Option<PathBuf>> {
        self.git(
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-path",
                "plangraph-decisions-fetch",
            ],
            5.0,
        )?
        .map(|value| {
            self.py
                .decode(&value)
                .map(|path| PathBuf::from(path.trim_end()))
        })
        .transpose()
    }

    /// Accept the remembered tip while tracking still preserves its history and log.
    fn cached_tip(&self, origin: &str) -> Result<Option<String>> {
        let Some(path) = self.cache_path()? else {
            return Ok(None);
        };
        let Ok(saved) = fs::read_to_string(path) else {
            return Ok(None);
        };
        let Some((saved_origin, head)) = saved.trim_end().split_once(' ') else {
            return Ok(None);
        };
        if saved_origin != origin || !crate::land::chain::full_sha(head) {
            return Ok(None);
        }
        let Some(tip) = self.tracking_tip()? else {
            return Ok(None);
        };
        if tip != head
            && (self
                .git(&["merge-base", "--is-ancestor", head, &tip], 5.0)?
                .is_none()
                || !self.same_log(head, &tip)?)
        {
            return Ok(None);
        }
        Ok(Some(head.to_owned()))
    }

    /// Save the last fetched ref together with the effective origin it came from.
    fn remember_tip(&self, origin: &str, head: &str) -> Result<()> {
        let path = self
            .cache_path()?
            .ok_or("cannot locate protected decision fetch cache")?;
        let _lock =
            atomic::lock(&path).map_err(|_| "cannot lock protected decision fetch cache")?;
        if self.tracking_tip()?.as_deref() == Some(head) {
            atomic::write(&path, format!("{origin} {head}\n").as_bytes())
                .map_err(|_| "cannot save protected decision fetch cache")?;
        }
        Ok(())
    }

    /// Pin the tracking ref once so the ancestry and log checks use the same commit.
    fn tracking_tip(&self) -> Result<Option<String>> {
        self.git(&["rev-parse", "--verify", TRACKING_MAIN], 5.0)?
            .map(|tip| self.py.decode(&tip).map(|tip| tip.trim_end().to_owned()))
            .transpose()
    }

    /// Equal Git blob IDs establish byte equality without loading both large logs.
    fn same_log(&self, saved: &str, tip: &str) -> Result<bool> {
        let blob_id = |head| self.git(&["rev-parse", "--verify", &self.blob_spec(head)], 5.0);
        let (Some(saved), Some(current)) = (blob_id(saved)?, blob_id(tip)?) else {
            return Ok(false);
        };
        Ok(self.py.decode(&saved)? == self.py.decode(&current)?)
    }
}
