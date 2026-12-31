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
    /// Every window of the account must stay above this floor.
    pub remaining_floor_percent: f64,
    /// A stricter floor for the weekly window alone; that window must then be fresh.
    #[serde(default)]
    pub weekly_floor_percent: Option<f64>,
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
            account.usable()
        })
        .reduce(f64::max);
    match fresh {
        Some(percent) => Quota::Fresh(percent),
        None if stale => Quota::Stale,
        None => Quota::Unknown,
    }
}

/// The quota of a non-native budget. All windows count against `remaining_floor_percent`; a
/// weekly floor also needs a fresh weekly reading, and a week at or below it is a ceiling.
pub(super) fn budget_quota(
    budget: &WriterBudget,
    rows: Option<&Value>,
    now: i64,
    max_age: i64,
) -> Quota {
    let Some(rows) = rows else {
        return Quota::Unknown;
    };
    let accounts = quota::account_quota(rows, &budget.quota_provider, now, max_age);
    let all = headroom(accounts.values());
    let Some(weekly_floor) = budget.weekly_floor_percent else {
        return all;
    };
    let weekly_rows = quota::weekly_rows(rows);
    let weeks = quota::account_quota(&weekly_rows, &budget.quota_provider, now, max_age);
    let weekly = headroom(weeks.values());
    // One account must meet both floors: its lowest window and its own fresh week.
    let fresh = |account: Option<&quota::AccountQuota>| account.and_then(|a| a.usable());
    let mut best: Option<f64> = None;
    let mut ceiling = false;
    for (name, account) in &accounts {
        let (Some(left), Some(week)) = (fresh(Some(account)), fresh(weeks.get(name))) else {
            continue;
        };
        if week <= weekly_floor {
            ceiling = true;
        } else {
            best = Some(best.map_or(left, |b| b.max(left)));
        }
    }
    let stale = accounts.values().chain(weeks.values()).any(|a| a.stale);
    match (best, ceiling, all, weekly) {
        (Some(percent), ..) => Quota::Fresh(percent),
        (None, true, ..) => Quota::Ceiling,
        (None, false, Quota::Fresh(_), Quota::Fresh(_)) if stale => Quota::Stale,
        (None, false, Quota::Fresh(_), Quota::Fresh(_)) => Quota::Unknown,
        (None, false, Quota::Fresh(_), other) => other,
        (None, false, other, _) => other,
    }
}

#[derive(Default)]
pub(super) struct Selection {
    pub writer: Option<Writer>,
    skipped: Vec<Value>,
}

impl Selection {
    /// The second at which a model can be above its floor again, only when every model of the
    /// order stood at a fresh ceiling; the earliest dated reset of any of them.
    pub(super) fn reset_until(
        &self,
        order: &[WriterBudget],
        rows: Option<&Value>,
        now: i64,
        max_age: i64,
    ) -> Option<f64> {
        if self.writer.is_some()
            || self.skipped.len() != order.len()
            || self.skipped.iter().any(|skip| skip["reason"] != "ceiling")
        {
            return None;
        }
        let rows = rows?;
        order
            .iter()
            .filter_map(|budget| {
                quota::reset_after(
                    rows,
                    &budget.quota_provider,
                    budget.remaining_floor_percent,
                    budget.weekly_floor_percent,
                    now,
                    max_age,
                )
            })
            .min()
            .map(|at| at as f64)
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
