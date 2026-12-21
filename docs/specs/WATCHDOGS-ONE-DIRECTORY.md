# WATCHDOGS-ONE-DIRECTORY

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:WATCHDOGS-ONE-DIRECTORY`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `c5799c853d0635980559667fa0316f7b8e1f10376c2e7ad36d3a30b9946b0ac4`
- tree SHA-256. `b9c04fc70b12385332f54988aff8243387cd493748cbe620eaeb329b1f16675b`
- evidence_after_deploy. Verify the generated inventory against deployed units and check one ruled-review-leg outage, recovery and repeated outage. Record each retirement and cutover before calling consolidation complete.

## Objective

Consolidate watchdog conditions under one Rust directory and generate a telemetry-backed inventory with deduplicated Inbox alerts.

## Decision sources

The supplied November 21 operator order and always-on I2 require discoverable telemetry-backed watchdogs whose timer triggers enqueue. `rust/worker-core/src/bin/flow-watchdog.rs::main` runs existing flow checks and `rust/worker-core/src/bin/flow_watchdog_review/mod.rs::alert` owns the ruled-review-leg condition. `rust/worker-core/tests/flow_watchdog.rs::ruled_review_leg_alerts_once_after_an_hour_of_reviews_elsewhere` already checks outage deduplication. `rust/pg-spawnd/src/session/watchdog_writer.rs::run`, `rust/plangraph-cli/src/router_liveness.rs::run`, and `docs/watchdog-migration.md:3` identify other native and legacy entry points. Use `docs/site-scripts-inventory.md:67` to reconcile externally deployed context and liveness watchdogs.

## State and ownership

Create one authoritative registry under worker-core’s watchdog directory, with one entry per active check and typed source, condition, trigger, owner, and Inbox alert identity. Use existing Inbox ownership for observation and recovery. Stable outage identity deduplicates repeated samples and replays. A missing telemetry join is a gap and cannot synthesize an outage or a recovery. Track migrated, active legacy and retired sources in cutover evidence until each external owner confirms replacement. Preserve retention and rollback boundaries for existing consumer state.

## Call paths

Move the ruled-review-leg condition into the shared watchdog directory and have the existing flow entry consume its result. Adapt other native producers one owning slice at a time; keep launch wrappers as delegations and timer checks enqueue-only. Query the registry to generate the inventory, including source coverage and active aliases. Add the path check to the existing required Rust policy gate, accepting allowlisted migration entries only by approved tracked identity. Reconcile service/installer paths in each affected owner’s migration before enabling all-directory enforcement.

## Reuse

Use `rust/plangraph-cli/src/oversight/inbox.rs::observe_with_coverage` for outage lifecycle and `rust/plangraph-cli/src/oversight/schedule.rs::is_due` for the existing scheduling boundary. Preserve the existing flow ruled-review behavior and receipt schema through its public binary.

## Tests

`watchdog_inventory_lists_running_checks_and_telemetry` validates the generated inventory against a declared runtime fixture. `watchdog_guard_rejects_new_out_of_directory_condition` drives the existing policy gate with a planted check. Extend the existing flow watchdog test with repeated observation, recovery, and second outage. Base has specific deduplication but lacks the consolidated inventory and path guard.

## Non-goals

Keep alert thresholds stable during moves. External project files and direct Python watchdog edits stay out of this card; owner-approved port cards name their retirement files.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --test flow_watchdog && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test watchdog_inventory && cargo test --locked --manifest-path rust/Cargo.toml -p pg-policy --test watchdog_paths`. Verify that all named fixtures are selected and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- Which existing checks count as watchdogs versus producer or launcher wrappers? Choose an owner-approved inventory by behavior or an explicit versioned list with owner sign-off. Default proposed is catalogue autonomous telemetry conditions and keep wrappers as declared entry points.
- How will the external context, liveness and host installer paths switch over? Use their owners’ approved port slices or keep a documented migration exception with a retirement gate. Default proposed is inventory immediately and apply all-directory enforcement only when the active roster is reconciled.
