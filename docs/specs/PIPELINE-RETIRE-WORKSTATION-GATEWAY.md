# Retire the workstation gateway after central verification

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, G6b and section 7, imported from 4bb26712d
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: 7b470a7a68d748d8e836f6e3abd018685f69b569d4b0def3829439a0214e4c74
tree SHA-256: 6b509237a9ab4be251be521b00ac5778bc24d3ac10c06ef656dc42ca0fd9069d
evidence_after_deploy: Store sanitized preflight, central-outage rehearsal and post-retirement receipts tied to the shipped checklist.

## Objective

Stop and disable the workstation gateway only after central proof and rollback rehearsal while preserving its data.

## Decision sources

D-7226 (D-b) selects one central upstream gateway and supersedes the local fallback in `router/DECISIONS.md` §7.2. D-7227 (D-c) excludes native Muse and direct Meta during cutover, rehearsal and rollback. G6a landed in PR #1441 under D-7262. Its merge establishes the checklist, while its actual deploy and drift receipts establish runtime readiness. The central edge proof from `OP-GATEWAY-API-EDGE-ROUTE` and the witnessed transport proof from `P1C-RECEIPT` must both be available before retirement. G2a's initial review slots are a landed prerequisite, recorded under D-7256. Require passing G1 transport proofs through join and gate for every current host on the same recorded upstream release and effective configuration. Freeze the fleet inventory, deployment and policy revisions, pre-stop service enabled and active values, retained data identity and both sets of client revision references. Refuse missing or ambiguous proof, revision or inventory drift, changed data identity or failed rehearsal.

## State and ownership

The attended operator owns the preflight, rehearsal and live receipts under existing deployment serialization. Record the service-manager active and enabled values immediately before stop. Separately record the currently effective central client revisions and the known-working pre-cutover client revisions retained by G6a, including their host overrides. The latter are the rollback input when central is unavailable. Rehearse central unavailability through a controlled probe using the attended maintenance path. Restore the retained workstation service to its captured enable/active state, reapply the pre-cutover settings on every configured host and verify effective routes and D-c exclusions before resuming reviews. Restore central client settings after rehearsal and verify central again before retirement.

Apply service-manager stop and disable using the site-configured service identity. Re-read effective parent route and child launch settings on every host immediately before stop. If the rehearsal or preflight changed, repeat validation before mutating the service. Check both resulting states, unchanged data identity and healthy per-host central routes. On interruption, re-read both states against the same preflight and either complete the remaining transition or roll back. On unhealthy central routes after stop, restore the recorded workstation service and pre-cutover client revisions. Repeat the same route and exclusion checks before resuming. Refusal and dry run change no service state.

## Call paths

Ship the procedure in `docs/omniroute-workstation-retirement.md`. Place a single fenced `json` block immediately after the literal comment `<!-- gateway-retirement-checklist -->`. Its UTF-8 JSON object has `schema_version: 1` and `steps`, an array of objects with `id`, `required_before` and `required_after`. For every step, both arrays contain these exact field names in order: `service_active`, `service_enabled`, `data_id`, `inventory_revision`, `deployment_revision`, `policy_revision`, `hosts`. Use the IDs in the order below. `rollback` is the conditional terminal step and is required in the checklist even in a successful run.

| Step ID | Required before and after |
| --- | --- |
| `preflight` | Capture service state, inventory, retained data identity and both client revision sets. Validate central route health, D-c and current per-host G1 and drift proof. |
| `rehearse-central-outage` | Show a healthy central baseline before the rehearsal and a failed central probe afterward. Service state, data identity and inventory remain bound. |
| `restore-workstation` | Read current state and restore the recorded preflight service state and pre-cutover client revisions. |
| `verify-workstation` | Read back the restored revisions, parent and child route health and D-c exclusions on every host. |
| `return-to-central` | Restore the saved central revisions and repeat healthy central, drift and witness read-back. |
| `stop-workstation` | Recheck central health and saved revisions. Require `service_active: false` after stop and preserve the initial enable state and data identity. |
| `disable-workstation` | Require the service to be stopped before disable and stopped and disabled after it, with the same data identity. |
| `postflight` | Read back stopped, disabled, retained data identity and healthy central routes and D-c on every host. |
| `rollback` | Record the interruption or failed probe, restore the preflight service state and pre-cutover client revisions, then verify workstation route health, D-c and retained data. A rollback is terminal for that receipt chain. |

Every `before` and `after` snapshot has `service_active` and `service_enabled` booleans, string IDs for `data_id`, `inventory_revision`, `deployment_revision` and `policy_revision`, and a `hosts` map keyed by sanitized inventory host ID. Every host entry has `route_target` (`central` or `workstation`), `parent_revision`, `child_revision`, `central_parent_revision`, `central_child_revision`, `pre_cutover_parent_revision`, `pre_cutover_child_revision`, booleans `parent_route_healthy`, `child_route_healthy`, `native_muse_excluded`, `direct_meta_excluded`, and nullable `g1_evidence_sha256` and `drift_receipt_sha256`. Preflight and each central proof step require both evidence digests for every host. Unknown or missing snapshot fields fail. The available health proof must match the route target and effective revisions. Check transitions from before to after and verify restart read-back against the last completed step before resuming. A changed inventory or protected binding requires fresh preflight.

The receipt input is one UTF-8 JSON object with `schema_version: 1`, `checklist_sha256` (hash of the exact fenced payload bytes, excluding the fences), and `receipts`. Each receipt object contains `sequence` (starting at 1), `step_id`, RFC 3339 UTC `observed_at`, nullable `previous_sha256`, nullable `rollback_reason`, `before` and `after`. Only the first receipt has a null predecessor. Only `rollback` has a reason, either `interrupted` or `central_unhealthy`. Hash compact JSON serialization of the parsed versioned Rust receipt struct in the specified field order, with map keys sorted, for the next receipt's `previous_sha256`. Require the same checklist, host set, data identity and pinned revisions throughout. `validate_retirement_receipts(checklist: &str, receipts: &[u8]) -> Result<RetirementOutcome, String>` reads the marked block and verifies the JSON schema and chain. Return `CentralReady` only for a valid prefix through `return-to-central`, `Retired` only after successful `postflight`, and `RolledBack` only after verified conditional rollback from an interrupted or failed attempt. A failed postflight must be followed by rollback to yield a terminal outcome. Other incomplete prefixes cannot authorize continuation.

`retirement_receipt_replay` uses the same validator for synthetic fixtures and attended evidence. For attended replay, run `cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test gateway_retirement retirement_receipt_replay -- --exact --nocapture` with `PLANGRAPH_GATEWAY_RETIREMENT_RECEIPT` set to the sanitized receipt JSON file path. A configured but unreadable file fails. Require the printed validated outcome for the attended phase before proceeding or accepting retirement. The test makes no service changes and posts no status.

## Reuse

Use `rust/worker-core/src/review_part_acceptance.rs::validate_review_join_with_families` for the join. In the integration test invoke the Cargo-built `plangraph` via `CARGO_BIN_EXE_plangraph` with `review --gate --repo DIR --base BASE --head HEAD` on an isolated Git fixture with the joined approval in the managed approvals directory. This drives the public `rust/plangraph-cli/src/review.rs::run` entry at lines 661–665 and the internal `rust/plangraph-cli/src/review_gate.rs::check` at line 169. Require a zero exit and the exact reviewed head, with the witness verification supplied by landed G1. Omit `--post-status`. Bind each fixture to the host inventory, upstream release and installed revision. Use the route and child read-back in `docs/opencode-gateway.md:67-79` and the retained endpoint and management drift procedures in `deploy/omniroute/README.md:39-75`. The G1/G6 planning review retained the instance through validation and rehearsal. Older OMNI-SYNC-DRILL and OMNI-WS-SYNC assumed an active local rollback instance. Treat rollback as an attended recovery under this checklist. Fresh central drift or witness failures block retirement.

## Tests

- `retirement_preflight` reads the shipped checklist and runs the actual G1 join and gate readers against per-host preflight receipts. Fail on missing/stale/ambiguous per-host proof, inventory drift or failed rehearsal, and assert no service-manager mutations for each refusal or dry run.
- `workstation_gateway_retired` replays the shipped checklist's ordered steps against service, data and route receipts. Validate stopped and disabled independently, same retained volume/directory identity and healthy central routes. Delete disable or rollback from the loaded checklist and assert failure. Change only the data identity in a post-stop receipt and assert failure. Replay interrupted stop and a post-stop central outage where pre-stop central settings still fail, and require restored workstation service plus the retained per-host client revision and successful D-c/route read-back before resuming. Feed sanitized attended preflight, rehearsal and postflight receipts to the identical validator.
- `retirement_receipt_replay` exercises the marked block and both input modes. Require `CentralReady`, `Retired` and `RolledBack` only for their valid terminal records. Reject a wrong version, missing before or after field, reordered step, broken predecessor digest, mismatched host proof and unreadable configured input.

## Non-goals

Exclude uninstall, data deletion, credential rotation, a new gateway fork and any new required family.

## Acceptance

`cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test gateway_retirement`

Complete only with passing G1 fixtures on every host, successful receipt replay for the outage rehearsal, stopped and disabled read-back, unchanged data identity and healthy central routes. Land from green main through the PR and merge queue under D-7266 and D-7267. The attended operator owns the separately authorized live step.

The card and tree budget 4 files and 656 added plus deleted lines for the implementation.
