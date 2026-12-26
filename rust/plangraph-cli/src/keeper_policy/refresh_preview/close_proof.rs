//! Keeper's prepared close facts. Host-sync owns install.json on each host. The controller
//! owns landing-queue.json and outcome.json in its copy of the writer's run directory.
mod outcome;
mod prepared;
mod vote;

pub(super) use outcome::{publish, Publication};
pub(super) use prepared::{Catalog, LegacyLanding, Prepared};
