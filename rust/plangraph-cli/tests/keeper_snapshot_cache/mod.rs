//! Acceptance tests for the committed snapshot cache through the installed daemon.
mod consumers;
mod fixture;
mod hooks;
use super::test_python;
pub(super) use hooks::install_packages;

use fixture::{run, Fixture};
use pyo3::prelude::*;

/// Register exact selectors through the shared database-aware daemon runner.
macro_rules! case {
    ($(#[$description:meta])* $name:ident, |$fixture:ident| $body:block) => {
        $(#[$description])*
        #[test]
        fn $name() {
            run(
                concat!(module_path!(), "::", stringify!($name)),
                |$fixture| $body,
            );
        }
    };
}

mod compression;
mod deployment;
mod lifecycle;
mod protocol;

case!(
    /// Rehearse idle consumers and their next committed generation.
    keeper_snapshot_cache_keeps_idle_consumers_coherent,
    |f| {
        consumers::exercise(f);
    }
);

/// Make a real event on the writer without coupling the test's publication schedule.
fn priority(f: &Fixture, n: u8) {
    f.mutate(|store, router| {
        store
            .call_method1("set_priority", (router, "demo:TASK", n))
            .map(drop)
    });
}
