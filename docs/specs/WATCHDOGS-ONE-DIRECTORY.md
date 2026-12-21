# WATCHDOGS-ONE-DIRECTORY

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:WATCHDOGS-ONE-DIRECTORY`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `43ad95e5d43d06eb9eeb7def49da4c6fe01f8486c73cc4326f43ac44f7ae58f2`
- tree SHA-256. `cb2a8732139d1c8fc26f023f3b76dcaa5c0343ab3cae7cdaf4d66041b3cdf314`
- evidence_after_deploy. Verify the generated inventory against deployed units and check one ruled-review-leg outage, recovery and repeated outage. Record each retirement and cutover before calling consolidation complete.

## Objective

Consolidate watchdog conditions under one Rust directory and generate a telemetry-backed inventory with deduplicated Inbox alerts.

## Decision sources

The November 21 operator instruction carried by the December 21 sb7 order and always-on I2 require discoverable telemetry-backed watchdogs whose timer triggers enqueue. `rust/worker-core/src/bin/flow-watchdog.rs::main` runs existing flow checks. `rust/worker-core/src/bin/flow_watchdog_review/mod.rs::Activity::alert` owns the ruled-review-leg condition. `rust/worker-core/tests/flow_watchdog.rs::ruled_review_leg_alerts_once_after_an_hour_of_reviews_elsewhere` already checks outage deduplication. `rust/pg-spawnd/src/session/watchdog_writer.rs::run`, `rust/plangraph-cli/src/router_liveness.rs::run`, and `docs/watchdog-migration.md:3` identify other native and legacy entry points. `docs/site-scripts-inventory.md:67` covers external context watchdogs. The liveness units and profiles are at `docs/site-scripts-inventory.md:59` and `:141`.

Shared implementation scope. Apply this part after `plangraph:PROMPT-ORDER-MEASUREMENT-S2-ATTESTED-COHORTS`, `plangraph:USAGE-LIMIT-EVIDENCE-NEVER-OLDER-THAN-6-HOURS` within one implementation batch and one owner. These parts edit shared paths (`capabilities.toml`, `docs/ci-gate.md`, `docs/host-tools.md`, `rust/pg-policy/src/lib.rs`, `rust/plangraph-cli/src/oversight/mod.rs`, `rust/worker-core/src/lib.rs`). The coordinator records the declared predecessor edges if the parts are dispatched separately.

## State and ownership

The shared `worker-core` directory owns pure migrated condition implementations and their telemetry input descriptors. Oversight still owns check registration and scheduling. `rust/plangraph-cli/src/oversight/config.rs::Config::parse` loads check and timer declarations from `checks.toml` and `timers.toml`. `rust/plangraph-cli/src/oversight/checks/mod.rs::CHECK_IDS` identifies the corresponding existing checks. The reporting inventory joins those live configs and deployed unit declarations to condition descriptors. It does not register or schedule checks. The existing flow binary owns ruled-review incident state and delivery. The existing Oversight Inbox owns deduplication and recovery for Oversight-managed checks. A missing telemetry join remains a gap. Record migrated, active legacy and retired consumers without mirroring schedule, deduplication keys or targets.

## Call paths

Move the ruled-review-leg predicate into the shared directory and have the flow binary call it, retaining its outage state and delivery. The Oversight command reads the existing check configuration and condition descriptors to emit an inventory with telemetry source and active aliases. Reuse the existing enqueue boundary for timers. Add the location check to the current required Rust policy gate. Reconcile each service and installer through its owning migration before enforcing the full directory rule. A reported runtime alias must resolve to an active check and authoritative condition.

Write each planned docs-map fragment as the single rule shown in its tree row. The name `docs-map.d/<fragment>.map` uses the lowercase SHA-256 of the trimmed source path. Update the applicable existing mapped documents in the same implementation change.

## Reuse

Inside `plangraph-cli::oversight` only, continue using `rust/plangraph-cli/src/oversight/inbox.rs::Inbox::observe_with_coverage` and `rust/plangraph-cli/src/oversight/schedule.rs::is_due`. The registry consumes Oversight configuration in that crate and the existing flow runtime consumes a pure worker-core predicate. Preserve the flow binary’s state, deduplication and receipt path. The dependency remains `plangraph-cli` to `pg-worker-core` as declared in `rust/plangraph-cli/Cargo.toml:15`.

## Tests

| Test ID | File | File status |
| --- | --- | --- |
| `watchdog_inventory_lists_running_checks_and_telemetry` | `rust/plangraph-cli/tests/watchdog_inventory.rs` | new |
| `watchdog_guard_rejects_new_out_of_directory_condition` | `rust/pg-policy/tests/watchdog_paths.rs` | new |
| `ruled_review_leg_alerts_once_after_an_hour_of_reviews_elsewhere` | `rust/worker-core/tests/flow_watchdog.rs` | changed |

`watchdog_inventory_lists_running_checks_and_telemetry` validates the generated inventory against a declared runtime fixture. `watchdog_guard_rejects_new_out_of_directory_condition` drives the existing policy gate with a planted check. Extend `ruled_review_leg_alerts_once_after_an_hour_of_reviews_elsewhere` with repeated observation, recovery, and a second outage. Base has specific deduplication but lacks the consolidated inventory and path guard.

## Non-goals

Keep alert thresholds stable during moves. External project files and direct Python watchdog edits stay out of this card; owner-approved port cards name their retirement files.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --test flow_watchdog && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test watchdog_inventory && cargo test --locked --manifest-path rust/Cargo.toml -p pg-policy --test watchdog_paths`. Confirm every test ID in the table appears in the corresponding suite’s `-- --list` output and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- Which existing checks count as watchdogs versus producer or launcher wrappers? Choose an owner-approved inventory by behavior or an explicit versioned list with owner sign-off. Default proposed is catalogue autonomous telemetry conditions and keep wrappers as declared entry points.
- How will the external context, liveness and host installer paths switch over? Use their owners’ approved port slices or keep a documented migration exception with a retirement gate. Default proposed is inventory immediately and apply all-directory enforcement only when the active roster is reconciled.
