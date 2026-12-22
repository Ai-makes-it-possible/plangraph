# FEEDER-TICK-DEADLINE-ONE-CLOCK

- plan_source. Supplied Keeper digest and order F2.
- base commit. b1c4eeed2d161168bef9beb39fb09daee0485c49
- card SHA-256. 585e9b346463231def60b74628e924178ab19289291d9a61c1d226c5f5a2ffee
- tree SHA-256. 42c6c62beb4a3c06eadc7db8f1f4c01f4838b2b10a9bc63c32c5109b0e532cef
- evidence_after_deploy. Record an installed dry pass and the bounded tick result.

## Objective

Read the admission deadline only before beginning a batch attempt.

## Decision sources

D-6826 and f23e983a7. The policy budget is measured from service entry in feeder/runtime.rs::decision. The service starts with a 110-second outer limit in deploy/systemd/pg-feeder.service. The reader paths currently use the shorter attempt cutoff too.

## State and ownership

Keep the launch and cleanup safety caps, the 20-second Keeper call cap, and the claim epoch lease. Use the outer Rust safety cap for startup reads. Expiration of the shorter budget reports `tick_budget` at the next attempt gate. An uncertain launch keeps its claims.

## Call paths

`feeder/workflow.rs::tick` calls `Launch::time_left` before a new attempt. Once begun, claim and rival checks use their own request limits and spawn is bounded separately. Every dropped batch member forces release and re-selection through `claim_batch`.

## Reuse

Keep the existing re-selection and release paths and adapter-side timeout capture.

## Tests

Retain the four related `feeder_slots` behaviors and the production-adapter deadline test. Add a case where the attempt cutoff has passed during a source read but the outer safety cap still allows the read to finish.

## Non-goals

Keep the shipped unit and policy defaults.

## Acceptance

Run the card command. The changelog records the deploy step.
