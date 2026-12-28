//! Decide which policy model can write before making any claims.
use super::{adapters, quota, Env, Task, WRITER_LEG};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;

/// An ordered model budget. The pool is the provider identity in quota snapshots.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriterBudget {
    pub model: String,
    pub quota_provider: String,
    pub remaining_floor_percent: f64,
}

/// The model of the native writer leg, from the one catalog function.
pub(super) fn native_model() -> &'static str {
    super::launch_text::writer_model()
}
pub(super) type Route = fn(&Env, &Path, &[Task], u64, Option<&str>) -> Option<Value>;

/// The identity used by the card, the brief and the event of one decision.
#[derive(Debug)]
pub(super) struct Writer {
    pub model: String,
    pub leg: String,
    pub family: String,
    pub harness: String,
    pub effort: Option<String>,
}

impl Writer {
    /// The existing native writer contract. Its card carries the effort and derives the
    /// trailer from its own model and effort, so no effort is fixed here.
    pub(super) fn native() -> Self {
        Self {
            model: native_model().into(),
            leg: WRITER_LEG.into(),
            family: "gpt".into(),
            harness: "codex".into(),
            effort: None,
        }
    }

    /// Whether this route builds a native batch card.
    pub(super) fn is_native(&self) -> bool {
        self.leg == WRITER_LEG
    }

    /// Read a usable implementation leg from the live route's returned fields.
    fn from_leg(leg: &Value) -> Option<Self> {
        Some(Self {
            model: leg["model"].as_str()?.into(),
            leg: leg["id"].as_str().filter(|id| !id.is_empty())?.into(),
            family: leg["family"]
                .as_str()
                .filter(|family| !family.is_empty())?
                .into(),
            harness: leg["harness"]
                .as_str()
                .filter(|harness| !harness.is_empty())?
                .into(),
            effort: leg["effort"].as_str().map(str::to_owned),
        })
    }

    /// The Writer trailer records the model and route that actually ran.
    pub(super) fn trailer(&self) -> String {
        let effort = self
            .effort
            .as_deref()
            .filter(|effort| !self.model.ends_with(effort));
        let model = effort.map_or_else(
            || self.model.clone(),
            |effort| format!("{}-{effort}", self.model),
        );
        format!(
            "Writer: {}/{model} ({} spawner run)",
            self.harness, self.leg
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Quota {
    Fresh(f64),
    Ceiling,
    Stale,
    Unknown,
}

/// Use only complete fresh accounts. A stale observation blocks that account.
pub(super) fn headroom<'a>(accounts: impl Iterator<Item = &'a quota::AccountQuota>) -> Quota {
    let mut stale = false;
    let fresh = accounts
        .filter_map(|account| {
            stale |= account.stale;
            account.fresh.filter(|_| !account.incomplete)
        })
        .reduce(f64::max);
    match fresh {
        Some(percent) => Quota::Fresh(percent),
        None if stale => Quota::Stale,
        None => Quota::Unknown,
    }
}

#[derive(Default)]
pub(super) struct Selection {
    pub writer: Option<Writer>,
    skipped: Vec<Value>,
}

impl Selection {
    /// Identify an item route that cannot produce a named pick.
    pub(super) fn trial_refusal(&self) -> Option<&str> {
        if let Some(writer) = &self.writer {
            return (!writer.is_native()).then_some(super::picks::INELIGIBLE_PROPOSAL);
        }
        self.skipped
            .iter()
            .filter_map(|row| row["reason"].as_str())
            .find(|reason| item_route_refusal(reason))
    }

    /// Record model identity and every preceding skip, including when no model was chosen.
    pub(super) fn report(&self) -> Value {
        json!({
            "chosen_model":self.writer.as_ref().map(|writer| &writer.model),
            "leg":self.writer.as_ref().map(|writer| &writer.leg),
            "skipped":self.skipped,
        })
    }
}

/// Whether the refusal is about the candidate's route and independent review.
pub(super) fn item_route_refusal(reason: &str) -> bool {
    matches!(reason, "no_route" | "no_independent_reviewer")
}

/// Evaluate each budget in order, then require both an implement leg and an independent review.
pub(super) fn select(
    order: &[WriterBudget],
    mut quota: impl FnMut(&WriterBudget) -> Quota,
    mut route: impl FnMut(Option<&str>) -> Option<Value>,
) -> Selection {
    let mut selection = Selection::default();
    let mut implementations = None;
    for budget in order {
        let result = (|| {
            match quota(budget) {
                Quota::Fresh(percent) if percent > budget.remaining_floor_percent => (),
                Quota::Fresh(_) | Quota::Ceiling => return Err("ceiling"),
                Quota::Stale => return Err("stale"),
                Quota::Unknown => return Err("unknown"),
            }
            let writer = if budget.model == native_model() {
                Writer::native()
            } else {
                let plan = implementations.get_or_insert_with(|| route(None));
                plan.as_ref()
                    .and_then(|plan| plan["legs"].as_array())
                    .into_iter()
                    .flatten()
                    .filter(|leg| leg["model"] == budget.model)
                    .find_map(Writer::from_leg)
                    .ok_or("no_route")?
            };
            let plans = route(Some(&writer.family)).ok_or("no_route")?;
            let reviews = plans["legs"].as_array().ok_or("no_route")?;
            if !reviews.iter().any(|leg| {
                leg["family"]
                    .as_str()
                    .is_some_and(|family| !family.is_empty() && family != writer.family)
            }) {
                return Err("no_independent_reviewer");
            }
            Ok(writer)
        })();
        match result {
            Ok(writer) => {
                selection.writer = Some(writer);
                break;
            }
            Err(reason) => selection
                .skipped
                .push(json!({"model":budget.model,"reason":reason})),
        }
    }
    selection
}

/// Preview the local spawner route using the launch's policy estimate and family fence.
pub(super) fn route(
    env: &Env,
    repo: &Path,
    batch: &[Task],
    estimate_tokens: u64,
    family: Option<&str>,
) -> Option<Value> {
    let mut command = adapters::python(env, repo);
    let card = json!({
        "repo":repo,
        "item_key": batch[0].key,
        "estimate_tokens":estimate_tokens,
        "files": batch.iter().flat_map(|item| &item.files).collect::<Vec<_>>(),
        "repository_review_required":true,
    });
    command
        .args(["-m", "plangraph.spawner.cli", "route", "--card"])
        .arg(card.to_string())
        .args([
            "--role",
            if family.is_some() {
                "review"
            } else {
                "implement"
            },
            "--json",
        ]);
    if let Some(family) = family {
        command.args(["--exclude-family", family]);
    }
    adapters::output(command).ok()
}
