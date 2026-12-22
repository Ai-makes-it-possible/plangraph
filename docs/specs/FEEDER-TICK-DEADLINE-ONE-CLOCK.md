# FEEDER-TICK-DEADLINE-ONE-CLOCK

- plan_source. Supplied Keeper digest and order F2.
- base commit. b1c4eeed2d161168bef9beb39fb09daee0485c49
- card SHA-256. 23c96285ec95e5dce5fd84377e82d6214ec4c307efee475f239a741ba57065c9
- tree SHA-256. db174b6fc9d468fd1771d285ab82308b29cc4f56c62957a54ed1ea25d08af7e7
- evidence_after_deploy. Record an installed dry pass and the bounded tick result.

## Objective

Use one work deadline for pre-admission Keeper reads and for the start of each batch attempt.

## Decision sources

D-6826 and f23e983a7. `runtime/command.rs::command` records the tick start and `runtime.rs::decision` installs the policy deadline from that instant. The service starts with a 110-second outer limit in deploy/systemd/pg-feeder.service. The first Keeper request is `form.rs::ready`. `adapters.rs::Keeper::call` passes the applicable deadline through `call_before` to `rust/worker-core/src/host_command.rs::capture_until`.

## State and ownership

Keep the launch and cleanup safety caps, the 20-second Keeper call cap, and the claim epoch lease. Pre-admission Keeper reads use the work cutoff and report `tick_deadline` when it expires. Attempt-history reads and principal checks in readback or scheduled shadow preserve that reason through the tick and shadow record. Non-Keeper discovery and the post-batch pacing snapshot use the outer Rust safety cap. Expiration of the work cutoff reports `tick_budget` at the next attempt gate. An uncertain launch keeps its claims.

## Call paths

`feeder/workflow.rs::tick` calls `Launch::time_left` before a new attempt. Once begun, claim and rival checks use their own request limits and spawn is bounded separately. Every dropped batch member forces release and re-selection through `claim_batch`.

## Reuse

Keep the existing re-selection and release paths and adapter-side timeout capture.

## Tests

Retain the four related `feeder_slots` behaviors and the production-adapter deadline test. `configured_work_budget_bounds_ready_and_validates_the_range` forces the first readiness request to stay pending past the one-second work cutoff, verifies the curl limit and request order, and keeps the original elapsed-time assertion. `source_reads_can_finish_after_the_batch_cutoff` covers non-Keeper discovery using the outer cap. The `feeder_safety` tests prefixed `keeper_deadline_` cover attempts and both principal-check modes. `pacing_snapshot_uses_the_hard_deadline` preserves the ready review count after the work cutoff.

## Non-goals

Keep the shipped unit and policy defaults.

## Acceptance

Run the card command. The changelog records the deploy step.
