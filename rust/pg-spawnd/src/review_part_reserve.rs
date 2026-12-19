//! Reserve capacity before asking the route adapter to refresh a split-review binding.

use super::attempt;
use crate::{
    errors::{RefusalKind, ToolError},
    placement::Args,
    review_part_scope::ScopePlan,
    review_split::admit_group,
    seat_admission::{is_queue_refusal, Fixed, Reservation},
};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path, time::Instant};

#[derive(Default)]
pub(super) struct Denied {
    pub(super) ids: BTreeSet<String>,
    pub(super) first: Option<String>,
}

impl Denied {
    /// Keep refusal order for the group report and exclude every denied leg from fallthrough.
    fn record(&mut self, id: &str, error: ToolError) {
        self.ids.insert(id.to_owned());
        self.first
            .get_or_insert_with(|| error.into_error_data().message.into_owned());
    }
}

pub(super) struct Claim {
    pub(super) leg: Value,
    pub(super) child: Args,
    pub(super) held: Vec<Reservation>,
    pub(super) inherited: bool,
}

pub(super) struct Request<'a> {
    pub(super) state: &'a Path,
    pub(super) args: &'a Args,
    pub(super) route: &'a Value,
    pub(super) initial: &'a Value,
    pub(super) latest: Option<&'a Value>,
    pub(super) scope: (&'a ScopePlan, usize),
    pub(super) policy: &'a Value,
    pub(super) allow_fallthrough: bool,
    pub(super) dry: bool,
    pub(super) inherited: bool,
    pub(super) deadline: Option<Instant>,
}

impl<'a> Request<'a> {
    /// Try eligible alternates in the current pass, refreshing only bindings that have capacity.
    pub(super) fn claim(
        &self,
        mut candidate: &'a Value,
        full: &mut BTreeSet<String>,
        denied: &mut Denied,
        revalidate: &mut impl FnMut(&Value) -> Result<Value, ToolError>,
    ) -> Result<Option<Claim>, ToolError> {
        loop {
            let id = candidate["id"].as_str().unwrap_or_default();
            if self.expired() || full.contains(id) {
                return Ok(None);
            }
            match self.reserve(candidate, revalidate) {
                Ok(claim) => return Ok(claim),
                Err(error) if is_queue_refusal(&error) => {
                    full.insert(id.into());
                    return Ok(None);
                }
                Err(
                    error @ ToolError::Refused {
                        kind: RefusalKind::LegBinding(_),
                        ..
                    },
                ) => {
                    denied.record(id, error);
                }
                Err(error) => return Err(error),
            }
            let Some(next) = attempt::next_leg(
                self.state,
                self.route,
                self.initial,
                self.latest,
                self.scope,
                self.allow_fallthrough,
                &denied.ids,
            ) else {
                return Ok(None);
            };
            candidate = next;
        }
    }

    /// Hold capacity across the live recheck and release it automatically on refusal or timeout.
    fn reserve(
        &self,
        candidate: &Value,
        revalidate: &mut impl FnMut(&Value) -> Result<Value, ToolError>,
    ) -> Result<Option<Claim>, ToolError> {
        let plan = json!({"first_leg":candidate,"legs":[candidate],"seat_admission":self.policy});
        let inherited = self.inherited && candidate["id"] == self.initial["id"];
        let mut held = Vec::new();
        let child = admit_group(
            self.state,
            &plan,
            if inherited { 1 } else { 2 },
            self.dry,
            self.args,
            &mut held,
            &mut Fixed::immediate(plan.clone()),
        )?;
        if self.expired() {
            return Ok(None);
        }
        let leg = if self.dry {
            candidate.clone()
        } else {
            revalidate(candidate)?
        };
        Ok((!self.expired()).then_some(Claim {
            leg,
            child,
            held,
            inherited,
        }))
    }

    /// The first pass has no deadline so a zero-wait request can take available seats.
    fn expired(&self) -> bool {
        self.deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
    }
}
