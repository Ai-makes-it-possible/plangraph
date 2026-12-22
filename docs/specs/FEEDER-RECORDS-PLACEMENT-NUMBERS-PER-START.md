# FEEDER-RECORDS-PLACEMENT-NUMBERS-PER-START

- plan_source. Supplied Keeper digest and order F2.
- base commit. b1c4eeed2d161168bef9beb39fb09daee0485c49
- card SHA-256. fe66f05a7bc51399d39f5893eef8d762c3cf79fc061d27e5e445bc6349c5f7cf
- tree SHA-256. e754b3db69507fbb2db37903f1861c419332b97bef03693f1ad78414e7e86826
- evidence_after_deploy. Retain a 24-hour placement report and the installed dry decisions.

## Objective

Expose the numbers and shared ranking behind feeder placement in the decision, its batches, and a read-only start report.

## Decision sources

D-7450 gate 4 and order F2. Read the writer request used by `rust/pg-spawnd/src/place.rs::observe` from the spawner state `placement-shadow/implement.json`. Use the same `rust/worker-core/src/admission/decide.rs::decide`, including resource and placement refusals. Use the same inventory of active writers as `feeder/sources.rs::runs`, grouped per canonical host. Include missing, stale and refused candidates from the configured writer roster with explicit coverage and nullable fields.

## State and ownership

The spawner request owns the measured placement inputs, including load per core, available memory and build mount free bytes. The shared chooser owns rank and winner. The feeder adds observed occupancy and records the output without a second scoring rule. Each batch row carries the same observation. Dry rows also retain it in the existing shadow store. Older rows stay readable.

## Call paths

During `feeder/runtime.rs::decide`, rank the writer snapshot at tick time. Identify the ranked winner and the actual local dispatch host explicitly, since the local feeder owns only its own launch and the spawner rechecks admission. In dry mode report a proposal on the shared winner when placement is known. Read the local feeder event journals with `plangraph feed placement-report --hours 24`. Count one admitted start per distinct run ID within the inclusive lookback, grouping by its actual host, and include the candidate measurements. Exclude dry, queued and refused events.

## Reuse

Extend `admission::Choice` to expose its ordered eligible hosts. Keep the existing event journal, dry shadow and resource gates. Record missing evidence instead of filling gaps with estimates.

## Tests

`feeder_placement_records_rank_refusals_and_counts` exercises the decision and report using different loads on eligible hosts, a host below its floor, dry and live result rows, replayed run IDs and the window edges. The placement-report CLI test reads the normal event journal without writes.

## Non-goals

No enablement, launch forwarding, unit changes, or apply-default changes.

## Acceptance

Run the card command and inspect the 24-hour report after approved installation. Require all eligible hosts to have fresh source readings before relying on the evidence for fleet rollout.
