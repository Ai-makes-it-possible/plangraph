# Retire the workstation gateway after central verification

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, G6b and section 7
base commit: 1eaad4bb1ff9ed9d524e24729c76f12787fb6336
card SHA-256: d8f34f3e9ab4fc02f989b5effeaba8f4b62a1b48dd0192656821a73d685e93b5
tree SHA-256: c6d75dcf3206778a2274804f94bfda45c181904b68ed291baf4aef2024092e4d
evidence_after_deploy: Store sanitized preflight, central-outage rehearsal and post-retirement receipts tied to the shipped checklist.

## Objective

Stop and disable the workstation gateway only after central proof and rollback rehearsal while preserving its data.

## Decision sources

D-b authorizes retirement and D-c excludes native Muse and direct Meta. Require deployed G6a and passing G1 transport proofs through join and gate for every current host on the recorded upstream release and configuration. Freeze the fleet inventory, installed revision, pre-stop service enabled and active values, retained data identity and both sets of client revision references in the preflight receipt. Refuse a missing host or fixture, ambiguity, revision or inventory drift, changed data identity or failed rehearsal.

## State and ownership

The attended operator owns the preflight, rehearsal and live receipts under existing deployment serialization. Record the service-manager active and enabled values immediately before stop. Separately record the currently effective central client revisions and the known-working pre-cutover client revisions retained by G6a, including their host overrides. The latter are the rollback input when central is unavailable. Rehearse central unavailability, restore the retained workstation service to its captured enable/active state, reapply the pre-cutover settings on every configured host and verify effective routes and D-c exclusions before resuming reviews. Restore central client settings after rehearsal and verify central again before retirement.

Apply service-manager stop and disable using the configured service name. Check both resulting states, unchanged data identity and healthy per-host central routes. On interruption, re-read both states against the same preflight and either complete the remaining transition or roll back. On unhealthy central routes after stop, restore the recorded workstation service and pre-cutover client revisions. Repeat the same route and exclusion checks before resuming. Refusal and dry run change no service state.

## Call paths

Ship the procedure in `docs/omniroute-workstation-retirement.md` with a fenced structured checklist block. Its ordered step IDs and expected before/after fields are the input to the Rust fixture. Cover preflight, outage rehearsal, restore client and service state, verify D-c/health, return to central, stop, disable, postflight and rollback on failure. The attended run captures service-manager read-back, retained data identity, G1 evidence references and route outcomes per step using the same receipt schema. Replay those captured receipts through the same fixture validator, `retirement_receipt_replay`, in its receipt-input mode before accepting the rehearsal or retirement. The test only reads receipts and fixtures. Live state changes stay in the attended maintenance path.

## Reuse

Use G1's production join and gate readers, including `rust/worker-core/src/review_part_acceptance.rs::validate_review_join_with_families` and `rust/plangraph-cli/src/review_gate.rs`. Bind the exact saved G1 fixtures to the host inventory and installed upstream revision. Reuse the drift and client rollback procedure in `deploy/omniroute/README.md` delivered by G6a. Round 1 G1/G6 retains the instance through validation and rehearsal. The older OMNI-SYNC-DRILL and OMNI-WS-SYNC assume a retained instance. Attended commit `6376eec1a` supplies G6a documentation. This item delivers its retirement checklist.

## Tests

- `retirement_preflight` reads the shipped checklist and runs the actual G1 join and gate readers against per-host preflight receipts. Fail on missing/stale/ambiguous per-host proof, inventory drift or failed rehearsal, and assert no service-manager mutations for each refusal or dry run.
- `workstation_gateway_retired` replays the shipped checklist's ordered steps against service, data and route receipts. Validate stopped and disabled independently, same retained volume/directory identity and healthy central routes. Delete disable or rollback from the loaded checklist and assert failure. Change only the data identity in a post-stop receipt and assert failure. Replay interrupted stop and a post-stop central outage where pre-stop central settings still fail, and require restored workstation service plus the retained per-host client revision and successful D-c/route read-back before resuming. Feed sanitized attended preflight, rehearsal and postflight receipts to the identical validator.

## Non-goals

Exclude uninstall, data deletion, credential rotation, a new gateway fork and any new required family.

## Acceptance

`cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test gateway_retirement`

Complete only with passing G1 fixtures on every host, successful receipt replay for the outage rehearsal, stopped and disabled read-back, unchanged data identity and healthy central routes.

The card and tree budget 4 implementation files and 495 added plus deleted lines.
