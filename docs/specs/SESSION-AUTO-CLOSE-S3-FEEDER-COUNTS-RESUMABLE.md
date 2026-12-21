# SESSION-AUTO-CLOSE-S3-FEEDER-COUNTS-RESUMABLE

- plan_source — Supplied keeper item `plangraph:SESSION-AUTO-CLOSE-S3-FEEDER-COUNTS-RESUMABLE`, batch sb13-1102, 2026-12-21 12.33 UTC.
- base commit — `38e38aaee`.
- card SHA-256 — `8e5fbc803396c43bab47c6aaa170490eb580311fe1515202c0b11cadb3eaa2cf`.
- tree SHA-256 — `f57a7921644fa0abbdc76503133281dc8af70af06787677e0d3e415ec465be71`.
- evidence_after_deploy — Required. After feeder deploy, record an exact-lane capacity row across one stop and resume.

## Objective

Keep stopped lanes resumable while releasing their running capacity.

## Decision sources

D-6826 assigns the feeder files to the feeder owner and requires a routing handoff. The lane marker is the single lifecycle input. On main rust/pg-session-resume/src/persist.rs::write_lane_resume publishes the stop object, so a state discriminator and a valid transition back to running must be available from its lifecycle owner before feeder activation. Extend docs/specs/FEEDER-HAND-LANES-COUNT-AND-HOLD.md by recognizing corroborated lifecycle stops while preserving its one-writer deduplication and item-hold rules.

## State and ownership

Keep lane item/file ownership and running resource accounting separate. Match the marker to a lane and its launch identity before applying it to a roster row. Report one resumable lane even with a matching stale running row. A marker from an older launch cannot suppress a newer running launch. Missing, malformed or ambiguous marker data leaves existing occupancy conservative.

## Call paths

E1. Add the lane-marker join in rust/plangraph-cli/src/feeder/sources.rs::runs after roster merge and before host facts. In rust/plangraph-cli/src/feeder/sources.rs::apply_facts preserve ownership while removing matched stopped rows from the running and unmeasured RAM counts. Set the existing writer_place_released flag for matched stopped rows and tag their existing capacity_wait fact with the lifecycle reason. Expose a separate resumable count in feeder runtime capacity output. Ensure an already claimed stopped lane is not selected for a new writer. Put marker reconciliation in its own module and keep sources.rs as the caller. Use the current run association for a stopped lane missing from ps. Ask the lifecycle owner to confirm the marker keeps a proven association sufficient to project that lane.

## Reuse

Reuse the existing run association and feeder host projection. Reuse marker identity from the lifecycle owner. Keep feeder’s lifecycle lookup limited to the lane marker.

## Tests

- **X1 · E1 · B1 · changed** — `rust/plangraph-cli/tests/feeder.rs` / `stopped_lane_releases_slot_and_retains_ownership`. Run feeder with a stopped marker and duplicate stale live roster evidence. Assert one resumable, a released slot and the original item/file claim. Repeat with running, malformed and old markers to assert conservative handling. Include a stopped lane whose live roster row has aged out, with a matching retained ownership row.

## Non-goals

Apply the feeder edit only through the feeder owner. Keep launch-record lifecycle inspection out of this reader.

## Acceptance

B1. Feeder integration tests prove the capacity and ownership outcomes. Obtain the routing handoff before implementing.

Run `cargo test --offline --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test feeder`.

## Open questions

- Q1. Who publishes the explicit running/stopped marker schema and launch discriminator? A (default) The lifecycle owner extends the marker under SESSION-CLOSE-RESUME-ON-FINDINGS before feeder dispatch. B Route a prerequisite marker-schema item through the lifecycle owner. Data-free inference in the feeder would leave stale markers ambiguous.
- Q2. What binds a stopped lane absent from the live roster to its ownership and host? A (default) A retained roster or admission row joined to the same marker launch identity. B Extend the lifecycle marker projection with the required typed facts under the lifecycle owner before feeder dispatch.

Resolve the docs-map placeholder through the repository fragment naming rule before dispatch. New source and test mappings must point to the documentation in the write set.
