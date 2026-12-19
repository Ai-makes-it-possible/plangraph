# Retire the workstation gateway after central verification

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, G6b and section 7, imported from 4bb26712d
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: 54f37a8e6644ba107514c7f5c64afb996753ae4a374e754d352060b06c8e9a8f
tree SHA-256: a29fadbd308c3cd3e89d4bd0dcbb14a6498ae062a8bac8c9ce3d70ac30f1ed8a
evidence_after_deploy: Store sanitized preflight, central-outage rehearsal and post-retirement receipts tied to the shipped checklist.

## Objective

Stop and disable the workstation gateway only after central proof and rollback rehearsal while preserving its data.

## Decision sources

D-7226 (D-b) selects one central upstream gateway and supersedes the local fallback in `router/DECISIONS.md` §7.2. D-7227 (D-c) excludes native Muse and direct Meta during cutover, rehearsal and rollback. G6a landed in PR #1441 under D-7262. Its merge establishes the checklist, while its actual deploy and drift receipts establish runtime readiness. The central edge proof from `OP-GATEWAY-API-EDGE-ROUTE` and the witnessed transport proof from `P1C-RECEIPT` must both be available before retirement. G2a's initial review slots are a landed prerequisite, recorded under D-7256. Require passing G1 transport proofs through join and gate for every current host on the same recorded upstream release and effective configuration. Freeze the fleet inventory, deployment and policy revisions, pre-stop service enabled and active values, retained data identity and both sets of client revision references. Refuse missing or ambiguous proof, revision or inventory drift, changed data identity or failed rehearsal.

## State and ownership

The attended operator owns the preflight, rehearsal and live receipts under existing deployment serialization. Record the service-manager active and enabled values immediately before stop. Separately record the currently effective central client revisions and the known-working pre-cutover client revisions retained by G6a, including their host overrides. The latter are the rollback input when central is unavailable. Rehearse central unavailability through a controlled probe using the attended maintenance path. Restore the retained workstation service to its captured enable/active state, reapply the pre-cutover settings on every configured host and verify effective routes and D-c exclusions before resuming reviews. Restore central client settings after rehearsal and verify central again before retirement.

Apply service-manager stop and disable using the site-configured service identity. Re-read effective parent route and child launch settings on every host immediately before stop. If the rehearsal or preflight changed, repeat validation before mutating the service. Check both resulting states, unchanged data identity and healthy per-host central routes. On interruption, re-read both states against the same preflight and either complete the remaining transition or roll back. On unhealthy central routes after stop, restore the recorded workstation service and pre-cutover client revisions. Repeat the same route and exclusion checks before resuming. Refusal and dry run change no service state.

## Call paths

Ship the procedure in `docs/omniroute-workstation-retirement.md` with a fenced structured checklist block. Its ordered step IDs and expected before/after fields are the input to the Rust fixture. Cover preflight, outage rehearsal, restore client and service state, verify D-c/health, return to central, stop, disable, postflight and rollback on failure. The attended run captures service-manager read-back, retained data identity, G1 evidence references and route outcomes per step using the same receipt schema. Replay those captured receipts through the same fixture validator, `retirement_receipt_replay`, in its receipt-input mode before accepting the rehearsal or retirement. The test only reads receipts and fixtures. Live state changes stay in the attended maintenance path. The validator uses site-neutral test identities and accepts sanitized attended receipts through an explicit input path. Receipts bind the step, host identity, deployed revision and preceding receipt, so missing or reordered steps cannot authorize retirement.

## Reuse

Use `rust/worker-core/src/review_part_acceptance.rs::validate_review_join_with_families` for the join and drive the installed `plangraph review --gate` path in `rust/plangraph-cli/src/review_gate.rs::run` with the G1 fixture evidence. The base validates joins and exact-head review coverage; require the landed G1 witness checks for the host proofs. Bind each saved fixture to the inventory, upstream release and installed revision. Use the route and child read-back in `docs/opencode-gateway.md:67-79` and the retained endpoint and management drift procedures in `deploy/omniroute/README.md:39-75`. The G1/G6 planning review retained the instance through validation and rehearsal. Older OMNI-SYNC-DRILL and OMNI-WS-SYNC assumed an active local rollback instance. Treat rollback as an attended recovery under this checklist. Fresh central drift or witness failures block retirement.

## Tests

- `retirement_preflight` reads the shipped checklist and runs the actual G1 join and gate readers against per-host preflight receipts. Fail on missing/stale/ambiguous per-host proof, inventory drift or failed rehearsal, and assert no service-manager mutations for each refusal or dry run.
- `workstation_gateway_retired` replays the shipped checklist's ordered steps against service, data and route receipts. Validate stopped and disabled independently, same retained volume/directory identity and healthy central routes. Delete disable or rollback from the loaded checklist and assert failure. Change only the data identity in a post-stop receipt and assert failure. Replay interrupted stop and a post-stop central outage where pre-stop central settings still fail, and require restored workstation service plus the retained per-host client revision and successful D-c/route read-back before resuming. Feed sanitized attended preflight, rehearsal and postflight receipts to the identical validator.

## Non-goals

Exclude uninstall, data deletion, credential rotation, a new gateway fork and any new required family.

## Acceptance

`cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test gateway_retirement`

Complete only with passing G1 fixtures on every host, successful receipt replay for the outage rehearsal, stopped and disabled read-back, unchanged data identity and healthy central routes. Land from green main through the PR and merge queue under D-7266 and D-7267. The attended operator owns the separately authorized live step.

The card and tree budget 4 files and 486 added plus deleted lines for the implementation.
