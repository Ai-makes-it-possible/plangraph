# LE-DEPLOY-EVIDENCE-ON-MERGED-OPEN-ITEM-CIRCULAR

plan_source: Keeper digest and D-6634, D-6647, D-6649. Router rule 9.23 (D-6790) requires production evidence.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: f482be8ca4c7ebc26abb4c528b3117816cf6a3bdeacbbe0fcbfe35269bc95c31

tree SHA-256: 0606fe56eb71137984063407058995e80c7f6a202b3db0b9ebddd84c1df23411

evidence_after_deploy: Attach the sanitized release ID, stale claim refusal, deploy evidence response and current-epoch audit event on a scoped canary.

## Objective

Demonstrate on the deployed Keeper that an authorized role can attach deploy evidence to a merged open item without a claim.

## Decision sources

The incident contrasted the router door with the claimant door. At base, `src/plangraph/keeper/store_verbs.py:52` admits open deploy evidence for the router door and `:83–153` already dispatches ordinary open deploy evidence to the merged-open path. The ordinary path validates role, project, matching epoch and qualified default-branch trailer, excludes run-scoped principals and checks concurrent changes. `tests/test_keeper_merged_open_deploy_evidence.py::test_merged_open_deploy_evidence_over_http` covers the old regression. D-3215 says reuse the landed fix. Close the deployed proof gap instead of porting a functioning store verb.

## State and ownership

The deploy operator uses a dedicated, scoped canary with a known qualified trailer on the configured default branch, current open epoch and a structured, valid deploy ref. Prepare separate canaries for ordinary and router attachments if exercising both. Only the existing Keeper write transaction may append proof and its audit row. The canary checks a matching verified row first so retries avoid a second attachment. A refusal leaves the item open with its epoch and claimant untouched. A canary must never force a claim.

## Call paths

Extend the Rust install readback's opt-in canary via `keeper_deploy.rs::Deploy::run`, reached from both `keeper_deploy::run` and `keeper_deploy::run_landed`. Use the existing site profile transport and verify observed identity before the canary mutation. Read the item and authenticated identity, exercise ordinary claim and require the stale-merged refusal, then send the intended ordinary deploy request as its scoped principal. Read back the proof and event. Exercise the existing distinct router door under its router profile. Abort on an unmerged fixture, an epoch mismatch, an unavailable verifier or an unexpected success of the claim. Surface the exact allowed evidence verb in the smoke result and operator docs. Tests drive the same request sequence against both a controlled old-server response and the existing Keeper fixture service. Keep server code read-only and write the fixture setup and assertions in Rust.

## Reuse

Use Keeper's existing stale trailer proof, deploy verification and evidence/event reads. Use the deployment smoke transport and release report. The existing Python path is read-only scope under D-7207.

## Tests

`open_merged_deploy_canary_checks_deployed_verb_and_epoch` drives the deploy smoke entry with positive and old-server bad-state responses, verifies no force-stale parameter, and fails on unverified, wrong-epoch or missing audit evidence.

## Non-goals

No new claimant privilege, bypass, automatic close or altered proof rules.

## Acceptance

Run the card check and the opted-in canary on the deployed release. The canary reports a verified deploy evidence row for the current epoch while the item is still open and unclaimed.
