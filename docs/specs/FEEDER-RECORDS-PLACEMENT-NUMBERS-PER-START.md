# FEEDER-RECORDS-PLACEMENT-NUMBERS-PER-START

- plan_source. Supplied Keeper digest and order F2.
- base commit. b1c4eeed2d161168bef9beb39fb09daee0485c49
- card SHA-256. 4f41fa095d6ea2e3f857fa88ecb1181de0e23783091721724eee8cb6fc29e93a
- tree SHA-256. 3c753a60490100cf6e22b2e03ca36b2ecce3e787f7ce3bd7df777c5e2f8c5a64
- evidence_after_deploy. Retain a 24-hour placement report and the installed dry decisions.

## Objective

Expose the numbers and shared ranking behind feeder placement in the decision, its batches, and a read-only start report.

## Decision sources

D-7450 gate 4 and order F2. Read the writer request used by `rust/pg-spawnd/src/place.rs::observe` from the spawner state `placement-shadow/implement.json`. Prepare one request in `rust/worker-core/src/admission/shadow.rs::read` for both callers. Stamp the observation clock, scope hosts and floors to the registered writer roster, and replace the supplied history with completed native run records. Pass it to `rust/worker-core/src/admission/decide.rs::decide` for placement and refusals. Use the same inventory of active writers as `feeder/sources.rs::runs`, grouped per canonical host. Include missing, stale and refused candidates from the configured writer roster with explicit coverage and nullable fields.

## State and ownership

The site operator supplies the spawner request with fresh host and readiness timestamps. The request owns the measured placement inputs, including load per core, available memory and build mount free bytes. The shared chooser owns rank and winner. The feeder adds observed occupancy and records the output without a second scoring rule. Each batch row carries the same observation. Dry rows also retain it in the existing shadow store. Older rows stay readable.

## Call paths

During `feeder/runtime.rs::decide`, rank the writer snapshot at tick time. Identify the ranked winner and the actual local dispatch host explicitly, since the local feeder owns only its own launch and the spawner rechecks admission. Only the winning local host proposes a batch when placement is known. A missing request exposes a coverage gap and retains ordinary local admission. Read the local feeder event journals with `plangraph feed placement-report --hours 24`. Count one admitted start per distinct run ID within the inclusive lookback, grouping by its actual host, and include the candidate measurements. Exclude dry, queued and refused events. Skip malformed lines and report their count.

## Reuse

Extend `admission::Choice` to expose its ordered eligible hosts. Keep the existing event journal, dry shadow and resource gates. Record missing evidence instead of filling gaps with estimates.

## Tests

`feeder_placement_records_rank_refusals_and_counts` exercises the decision and report using different loads on eligible hosts, a host below its floor, dry and live result rows, replayed run IDs and the window edges. `placement_report_reads_the_existing_feeder_journal` drives the CLI with a torn journal. `feed_command_applies_shared_ranking_and_records_placement` drives a local win, peer win after learned demand, no admitting host, unregistered role, a mixed-case host alias and missing readings. The same peer win refuses the live mechanics before claiming.

## Non-goals

No enablement, launch forwarding, unit changes, or apply-default changes.

## Acceptance

Run the card command and inspect the 24-hour report after approved installation. Require all eligible hosts to have fresh source readings before relying on the evidence for fleet rollout.
