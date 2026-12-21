# PLACEMENT-DELL-FIRST-DEFAULT

plan_source: Supplied item contract for plangraph:PLACEMENT-DELL-FIRST-DEFAULT, batch sb11-1102
base commit: 38e38aaee
card SHA-256: 72e3d08bc981ceefb14262a4923d2a63c7bd726d4bad2828ebaaa45833a4a493
tree SHA-256: 433f4f63b39ac833f1a0ffeb8f8869180443346bd880fc25d0b53b4e06099e09
evidence_after_deploy: Under the host owner's scope, use a real unnamed launch from the shared coding host with the designated Dell worker above its floor. Attach its target run record, the route reason and a controlled below-floor refusal. Obtain two reviewer families and green CI.

## Objective

Select and record a RAM-admitted default host on session and spawn routes.

## Decision sources

D-5528 sets the floor for every host. D-5539 and D-5553 govern the unnamed scan and the L1 default. Read enabled hosts, the local alias, role, explicit or saved target, MemAvailable and the run's reservation. Compare available memory after reservation to the common floor. Swap counters have no role. Keep explicit target validation, last-resort eligibility and saved-target semantics. The current local-index scan and alert-and-launch fallback are in `rust/pg-spawnd/src/session/placement.rs`. This item replaces those behaviours for unnamed new launches and requires admission for explicit launches.

Q1. Should the requirement “the designated Dell worker before the shared coding host” establish an explicit L1 preference independent of headroom, or break ties after the common headroom ranking? The proposed default is to use the explicit L1 default while it admits, and use headroom then stable policy order for other unnamed routes. Confirm the priority with the operator.
Q2. Does 3 GB mean 3,000,000,000 bytes or 3 GiB? The proposed default is 3,000,000,000 bytes as written in D-5528. Treat equality as admitted.

## State and ownership

The origin owns the selection decision. Record requested and selected host, observed headroom, and structured skip/refusal reasons in existing route or launch evidence. A route preview owns no reservation. A real launch rechecks admission at the receiving host before process creation. When all hosts fail, return the named failure for each checked host and start nothing.

## Call paths

E1. Route the Rust session command and the exported legacy host selector through the same scan, so the compatibility caller receives the same refusal (`rust/pg-spawnd/src/session/mod.rs::legacy_host`). Preserve saved target and SSH handoff on respawn.
E2. Attach chosen host and reason to route output and use the same decision for the real spawn. Route compatibility overflow through the native placement decision with one Rust call replacing the displaced Python selection. Keep disk, repository and readiness inputs to the decision, and serialize the reason from the same admitted choice. Share the policy core through `rust/worker-core/src/package_placement.rs::choose`. `rust/pg-spawnd/src/placement.rs::route`, `rust/pg-spawnd/src/place.rs`, `src/plangraph/spawner/overflow.py::memory_refusal`.

## Reuse

Use the existing host registry, target classification, local and remote memory readers and decision log. Keep worktree, disk and capacity checks in their existing owners.

## Tests

- **E1**, new, `rust/pg-spawnd/tests/fleet_launch_parity.rs`, `unnamed_session_selects_best_admitted_host` drives session dry run and the real launcher with a disposable SSH target.
- **E2**, new, `rust/pg-spawnd/tests/placement_tools.rs`, `route_reports_selected_host_and_memory_refusal` drives route tool and placed spawn against the same readings.

## Non-goals

This slice owns the RAM selection and decision evidence. The R6B launch barrier, R9 fleet swap and R11 planner migration have separate acceptance.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test fleet_launch_parity --test placement_tools` and the card smoke checks. Verify every listed E-row runs at its named target. Register the fixture in the fleet-launch target's existing harness so its named success is visible. Attach green CI and the item's required independent review.
