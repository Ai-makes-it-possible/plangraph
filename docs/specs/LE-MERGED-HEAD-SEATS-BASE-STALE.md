# LE-MERGED-HEAD-SEATS-BASE-STALE

plan_source: Accepted pipeline plan v1.1, A12 (§12). Keeper key confirmed against the captured item index.

base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main, D-7251)

card SHA-256: 4ca6b2e39e183c470870c7b6b8036c1bca8e1ead36191790a58f8b01e78585dc

tree SHA-256: 66c9724fef1801c180d3793394edfde2e7867f159455993d5619043d45e617df

evidence_after_deploy: Run a synthetic working-branch trial against a stationary then advanced tracking ref on the deployed writer, with separate read-back from two project checkouts.

## Objective

Base writer admission on a per-project pushed tracking ref and implement the existing ancestry gate in Rust.

## Decision sources

- Accepted plan §12 A12 and D-7251, and keeper key LE-MERGED-HEAD-SEATS-BASE-STALE, define the repair. `src/plangraph/spawner/base_fresh.py::_check` currently fetches the remote default branch to its tracking namespace and compares ancestry. `rust/plangraph-cli/src/base_fresh.rs::check_ref` shells back into that Python check. `rust/pg-spawnd/src/native_writer_base.rs::admit_review_main` separately checks native writer admission at worktree preparation.
- Define optional local common-repository Git config `plangraph.writerBaseRef` owned by the operator. Read only the trusted registered source checkout's local common config, ignoring system, user, environment and candidate-controlled config. Value is a single canonical pushed tracking ref under `refs/remotes/origin/`; resolve the default from the registered checkout's symbolic origin HEAD (fallback pushed main when absent). Fetch the corresponding exact origin branch and bind the verified commit, without looking up the current working branch or candidate merge ref. Invalid, duplicate or unserved configured ref refuses. CLI writer JSON reports the chosen ref, source of choice and compared full commits. For forwarded checkouts verify the owner uses the same effective ref and pins the same observed commit, using existing placement and origin checks. A moved authoritative ref triggers the same staleness refusal, including a movement after a prepared receipt. The check never substitutes the local checkout's HEAD for the authoritative tracked tip.
- Position the format in a typed shared Rust check request with repo, default override, fetch policy, head, purpose, timeout, and optional existing native review basis/run identity. Its result keeps the old fields and reasons (`ok`, `behind`, `origin_sha`, `base_sha`, `default_branch` and single-line reason), adding the writer tracking ref and effective tip. Use this configuration for the general inferred-base check shared by writer and ordinary checkout admission. Explicit review-basis, pinned bundle and worktree-base callers keep their explicit protected reference. Preserve review/writer separation, `base_decision` admission and D-5661 review evidence binding. Keep native writer-start freshness separate from `review-main` pinning and the diff scope.

## State and ownership

The Rust check owns bounded Git subprocesses and the resolved ref/tip for the current attempt. Fetch through an attempt-owned pin to avoid racing read-back of a shared tracking ref. Release temporary refs on refusal, success, dry run and partial failure. Use the existing per-run native pin namespace and its cleanup on crash for start receipts. An exact tracked tip change between admission and process start invalidates the prepared receipt and requires a new admission. Existing service owns refusal persistence and attempt-checkout cleanup. At the final launch boundary re-read the configured authoritative tip and report `base_stale` if it advanced beyond the proposed writer base. Exact verified ancestry still admits a based-on-current writer.

## Call paths

Port the Git check body of `src/plangraph/spawner/base_fresh.py::_check` into shared Rust. Move the native start floor check in the same change. The configured ref controls the freshness decision for ordinary writer starts in `native_writer_host.rs::prepare_at`. Keep the existing explicit merge-repair branch and its `merge::request` validation, including a deliberately pinned older base. Capture the existing review-main reference separately for later review verification. A legacy review-main ancestry check must no longer refuse a writer start before that review. Its Python caller becomes one Rust command call in the same commit, with `Python-Edit: D-7250 Rust command cutover`; use the existing `admit_base` wrapper for card binding, refusal persistence and cleanup. Use the current check request's explicit ref and basis fields to choose the protected-review mode. The unqualified writer check needs no new Python branch or role plumbing. `runner.py` and `service.py` call this wrapper at admission and just before a worktree launch, and `sessions.py` calls it when resuming. `git_guard.py::run_tree` retains its existing default-specific lease behavior. Wire the native writer start in `native_writer_base.rs` through the same shared check after pinning the proposal. Review CLI `review_git.rs` continues through `check_ref` in review mode. Continue to accept only its existing exact review range and proof rules. Apply the OpenCode and supervisor adapters through their existing launch route, including E03, E06–E11 and E18/E23 consumers of the shared base-check machinery. No vote or approval rules change.

## Reuse

Reuse native writer `pin_ref`, the existing review-basis checks and result fields, registered source repo resolution, and the one accepted/refused return path of `admit_base`. MAP2 predates A12. The keeper key's older merged-review fix appears in `ecbdc1242` and `0d5cea532`; preserve equivalent review behavior on main and do not cherry-pick the retired Python check. This new writer-start case begins on main.

## Tests

- `writer_starts_during_working_branch_trial_on_stationary_tracking_ref` drives CLI and supervisor MCP writer start including a native worktree. Put an untested candidate on the working branch, hold the configured tracked upstream still, and require an actual fake-worker start with the correct pin. Test both implicit default and explicit override.
- `advanced_authoritative_ref_refuses_writer_launch_and_resume` advances the tracked upstream between prepare and launch, and between an old record and resume. Verify `base_stale`, no process start and no temporary pin or queue leak.
- `writer_base_ref_readback_is_project_local_and_validated` drives the JSON command across two independent repositories, checkout subdirectories, detached checkout, invalid and missing refs, and duplicate local values. Prove the candidate working tree cannot override the trusted config.
- `base_fresh_port_preserves_native_review_and_waiver_bindings` exercises both `plangraph base-fresh` and prior supervisor review preparation on a safe synthetic history. Cover exact native/legacy review basis, verified bundle origin, fetch failure and previously documented waiver limits. Keep existing base and moving-main regressions passing.

## Non-goals

Retain review witness, review-basis pins, authorization and landing-gate behavior. The configured freshness ref does not set the writer's Git diff base.

## Acceptance

Run the focused targets in the card, including the native writer unit cases. The release receipt must show the stationary-tracking launch, moved-tracking refusal and per-project CLI readback.

The card and tree name the complete implementation write set. Add source-to-doc mappings for the new Rust paths. The implementation uses synthetic fixtures. A protected replay bundle remains outside the repository. Any protected gate-path edit requires `Gate-Edit: D-7247`.

Ship with: none (this P10 writer-start repair precedes the batch placement changes)
