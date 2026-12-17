# RELEASE-RECEIPT-CARRIES-REGISTRY-SEED-AND-ROUTE-DIGESTS

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, V5, §§2, 4, 7, 11 and 12; MAP2-plan-to-keeper.md, V5.
base commit: main 9b942c361cfe597f91bce5c4d73be8ab06c5d430; named readiness and live dependencies apply.
card SHA-256: c822c1c40a240e2d9c32082ba8fb5c314a6c0319132296c6aef35a8347cddf03
tree SHA-256: bd517e9074d68606c5bbcf8f90b642d22359f2e39230bbafe8d3f9bad4654103
evidence_after_deploy: Supply the private evidence bundle by argument, independently replay its bound inputs, and attach a scrubbed summary with data completeness and any refusals.

## Objective

Bind tested release bytes to installation and the running service, then trial reuse of tested binaries per compatible target.

## Decision sources

- Accepted plan §4 V5, §7, D-7251 and review r1 V5. Start from main after V1 evidence. Bundled host deployment exists on alpha in `43b4c90ad`: reuse by cherry-pick if missing by dispatch, including its host deployment checks and docs. R2/W3's cost observation is secondary to identity. Verified in `deploy_manifest/stamp.rs::ReleaseStamp::from_revision`: the current digest covers the Rust tree, manifest and exceptions. The embedded batch-writer skill at `rust/pg-spawnd/src/session/mod.rs:477–480` needs its own committed input coverage. The CI helper uploads and nextest archives are independent today. A CI green status alone does not attest those exact production binary bytes.
- Source authority is the pinned Git object and existing successful required CI for the exact candidate. Existing `ReleaseReceipt` is extended to schema 3: build and activation heads, target triple, build profile and compiler/feature/lock input digests, release input digest covering transitive embedded skills, and identity for each release binary. The existing CI release build publishes the artifact plus an immutable receipt with the exact artifact digests and evidence of exercised production bytes, after running smoke against that same artifact. Never treat a nextest archive or matching filename as that artifact. Compat requires exact declared triple, profile, feature and input match. For docs-only reuse, distinct build and activation heads are allowed only after normal approval and equal computed inputs.

- The schema-3 identity names SHA-256 digests for the embedded skill, the committed registry `catalog/ai-registry.json`, the catalog seed actually loaded and the effective route. The CI stamp hashes the committed registry and shipped route projection `deploy/omniroute/combos.json` as bytes from the candidate revision. For release consumers that exercise planning, the smoke hashes the effective route projection after generation by `rust/plangraph-cli/src/host_sync_release/projections.rs::refresh` and reads the loaded seed from the existing typed plan response's `catalog_seed_sha` emitted by `src/plangraph/planner/routing.py::plan_spawn`. Use identical profile inputs at test and install. The private site receipt separately records any effective local route digest and the profile used for its smoke. Persist digests only. Consumers with no planning inputs record typed `not_applicable`. Unobservable applicable identity refuses promotion.

## State and ownership

- CI owns the tested receipt. Host-sync owns the staged install receipt, protected by existing rollout serialization. Refuse missing, inconsistent or unknown candidate/profile/input/digest evidence before replacing files. Reuse snapshot/restore; keep prior executable and receipt as one generation until the new running service and executable digests match. The existing rollout health step reads the running service unit and its process executable (or equivalent platform identity); an on-disk executable check complements running readback. Smoke exercises the embedded-skill path and records the digest actually exercised. Stop after first mismatch, atomically restore and verify the prior receipt and running digest. Dry-run validates inputs with zero writes. Crash reconciles pending activation before promotion. Old receipts remain inspectable and trigger normal rebuild/verification before being eligible for tested promotion.

## Call paths

- `host-sync`, host-sync check and canary/rollback use `host_sync_release.rs::{install_with,readback}` and `host_sync_release/rollout.rs`. CI emits the receipt from the existing trusted workflow and deployed test. The attended operator supplies a private bundle directory to rollout replay and attaches the scrubbed summary. The existing release gate and ENTRY D paths remain the authority for publishing approvals and applying ref effects. Gate-managed workflow paths require `Gate-Edit: D-7247`.

## Reuse

- Keep `ReleaseStamp::from_revision` and `ReleaseReceipt::{save,load}` as the identity and persistence boundary. Use `release_inputs_clean` with the same named committed inputs as the stamp. Extend the existing projection readback and running smoke. F10's I-03 consumes the schema-3 source/build/running identity, embedded-skill digest and same-input reuse result.

## Tests

- `embedded_skill_invalidates_stamp_but_docs_control_reuses` drives stamp, real staged install and running smoke with synthetic Git commits and records. `promotion_refuses_artifact_profile_target_or_candidate_mismatch` drives rollout with changed input, hash and target including a stale running PID with current files and independent registry, loaded seed and effective-route mismatches. `rollout_failure_restores_running_binary_and_receipt` drives failed smoke and interrupted activation followed by rollback/restart. Preserve current legacy receipt, docs-only build reuse, install digest and rollback controls. Assert typed identity across all phases, absent on base.

## Acceptance

- Require embedded-only change, ordinary docs-only control and wrong artifact/profile/target/input cases to behave at stamp, install and running smoke, then verify rollback, in that order. The promotion experiment is two matched weeks on compatible targets, with at least five alternate candidate pairs per target. Adopt per target if compile+pack CPU from V1 falls by at least 25% and median verified activation wall time falls by at least 15%, with zero identity violations or unverified rollbacks and no greater than 5% p90 gate-to-ready increase. Use CI artifact/test receipts, host rollout phase records and V1 CPU measurements. Abort promotion on first integrity or restore failure, revert to the verified local-build path, and retain every outcome. Sparse or incompatible input is inconclusive. Card checks plus private, independent replay of all phases and the documented aggregate complete acceptance.

## Non-goals

- No cross-target promotion, nextest substitution, test or approval bypass, or independent installer.

### Command and scope handoff

The card and tree name the allowed writer paths, including regression tests carried from listed candidates. If the accepted S1/DUP-GATES registry has not landed, hand its owner the documented command and its entry point for the single future registry. Once deployed, use the S1 schema for registration.

Ship with: none (release identity and target trial have dedicated CI and rollout scope)
