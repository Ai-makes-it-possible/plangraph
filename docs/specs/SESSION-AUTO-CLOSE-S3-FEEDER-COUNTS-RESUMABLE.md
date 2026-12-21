# SESSION-AUTO-CLOSE-S3-FEEDER-COUNTS-RESUMABLE

- plan_source. Supplied keeper item plangraph:SESSION-AUTO-CLOSE-S3-FEEDER-COUNTS-RESUMABLE, batch sb13-1102, 2026-12-21 12.33 UTC. Brief SHA-256 3e877a3704b3561587b0539ced6326bd282df9be537d1538e94341fe95e7c300
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. b9bdcff68abf5ef9a178305892ecc2c18922b9a7e3574d4e71fdf670fb603f18
- tree SHA-256. cf864a64f868ee68cadc8868679e88d2a7ba5d0720807875250c0a01a80d3a4d
- evidence_after_deploy. Required. After feeder deploy, record an exact-lane capacity row across one stop and resume.

## Objective

Keep stopped lanes resumable while releasing their running capacity.

## Decision sources

D-6826 assigns the feeder files to the feeder owner and requires a routing handoff. The lane marker is the single lifecycle input. On main rust/pg-session-resume/src/persist.rs::write_lane_resume publishes the stop object, so a state discriminator and a valid transition back to running must be available from its lifecycle owner before feeder activation. Extend docs/specs/FEEDER-HAND-LANES-COUNT-AND-HOLD.md by recognizing corroborated lifecycle stops while preserving its one-writer deduplication and item-hold rules.

## State and ownership

Keep lane item/file ownership and running resource accounting separate. Match the marker to a lane and its launch identity before applying it to a roster row. Report one resumable lane even with a matching stale running row. A marker from an older launch cannot suppress a newer running launch. Missing, malformed or ambiguous marker data leaves existing occupancy conservative.

## Call paths

- E1. Extend rust/plangraph-cli/src/feeder/sources.rs::runs and rust/plangraph-cli/src/feeder/lanes.rs::live_lane_runs at the collection boundary. The marker is the sole lifecycle input. Join it to retained ownership evidence by lane, host, launch run and launch timestamp before filtering active rows. Select the newest valid transition for that launch. A stopped marker changes the feeder’s typed local lifecycle projection to resumable and sets writer_place_released. A running marker for the current launch restores ordinary running capacity. Discard any unverified resumable projection from an external PS row. Include a stopped row with no live roster entry only when a retained admission row identifies the same lane and claim. Use rust/plangraph-cli/src/feeder/run.rs::Run::active so verified resumable records remain active for item/file ownership. rust/plangraph-cli/src/feeder/selection.rs:226 already gates claim and write overlap on the active and writer predicates. Keep host-capacity facts separate. Exclude the verified resumable row’s running slot and unmeasured RAM, count it once by launch identity and surface the count in capacity output. A stale marker never suppresses a newer live run.

## Reuse

Reuse the existing run association and feeder host projection. Reuse marker identity from the lifecycle owner. Keep feeder’s lifecycle lookup limited to the lane marker.

## Tests

The renderer’s changed marker denotes a check affected by the implementation. The test status and tree label identify whether its function is new on this base.

- X1. E1, changed. cargo target feeder::stopped_lane_releases_slot_and_retains_ownership. Asserts B1's observable. New test in rust/plangraph-cli/tests/feeder.rs. Cover stopped PS rows, duplicate stale live rows and absent live rows with retained admission evidence. Verify exactly one resumable count, no running slot or RAM charge and continued item/file exclusion. Verify a newer running launch supersedes stale stopped evidence.

## Non-goals

Apply the feeder edit only through the feeder owner. Keep launch-record lifecycle inspection out of this reader.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Feeder integration tests prove the capacity and ownership outcomes. Obtain the routing handoff before implementing. | X1 |

Run the card’s check command: `cargo nextest run --offline --locked --manifest-path rust/Cargo.toml --no-tests=fail -p plangraph-cli -E 'binary(=feeder) & test(=stopped_lane_releases_slot_and_retains_ownership)'`.

## Prerequisites for dispatch

The docs-map owner must land a separate policy change mapping rust/plangraph-cli/src/feeder/resume_markers.rs to docs/writer-feeder.md before this card is admitted. Compute the canonical fragment from that exact source pattern with rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path, and reconcile docs-map.d/unmapped.json if the mapping covers existing inventory paths.

The implementation card uses the already-landed mapping. It carries no unresolved fragment path or policy edit.

## Open questions

- Q1. Who publishes the explicit running/stopped marker schema and launch discriminator? A (default) The lifecycle owner extends the marker under SESSION-CLOSE-RESUME-ON-FINDINGS before feeder dispatch. B Route a prerequisite marker-schema item through the lifecycle owner. Data-free inference in the feeder would leave stale markers ambiguous.
- Q2. What binds a stopped lane absent from the live roster to its ownership and host? A (default) A retained roster or admission row joined to the same marker launch identity. B Extend the lifecycle marker projection with the required typed facts under the lifecycle owner before feeder dispatch.

Resolve the docs-map placeholder through the repository fragment naming rule before dispatch. New source and test mappings must point to the documentation in the write set.
