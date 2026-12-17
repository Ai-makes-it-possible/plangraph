# LE-LAUNCHERS-IN-REPO-WRITER-SEAT

plan_source: PLAN-pipeline-2026-12-17.v1.1.md §3.6 C5, §7, §12 D-z and D-7251 and MAP2-plan-to-keeper.md
base commit: green main containing the bootstrap, G3 typed findings and G4 joined delivery proof, or their dependency-closed pushed head per D-7251. Repository inspection pinned to 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: a54827af64fa897ca5bb25b8f6dad8ac83037880135ded6ceefbc3c11affa132
tree SHA-256: 86b460a9cc3e96be0e891b6e0782a6f552bb4daff49f496a9105926418b548ff
evidence_after_deploy: redacted hand-to-CLI parity and cutover summary

## Objective

Run the recorded attended launch, Git bundle and collector cases through plangraph review before retiring the replaced hand tools.

## Decision sources

- Accepted plan §3.6 C5, §7 and §12 D-z. MAP2 §1 names G4 REVIEW-PARTS-JOINED-VERDICT-COUNTS-FOR-LANDING as predecessor for collector parity. R3 §1 identifies CLI freshness, exact head and seat routing. Attended priorities rank 15 names the private launch, bundle and collector inventory. Plan reviews r1–r3 require parity before deletion.
- Use the stated base. G3 (LE-REVIEW-VERDICT-EXTRACT-DROPS-CODEX-RUNS) supplies the typed terminal findings and G4 supplies the authoritative split manifest, delivery proof and joined-result validator. Collect full protected source results through those contracts. Main's compact receipt tail drops findings (`rust/worker-core/src/review_part_receipt.rs:21–25`). Rebase and review this delta when a predecessor changes. Reuse scoped plan-order entry and non-review behavior from `0effe4905`. Its review seat path at `rust/plangraph-cli/src/plan_order_launch.rs:79–94` needs the canonical delegation below. Apply the attended cutover in `781370df4` only after parity.

## State and ownership

The attended hand exporter supplies a Git bundle using the existing export layout at `src/plangraph/spawner/overflow.py:680` and a version 1 JSON sidecar at `FILE.json` with literal base and head commit IDs, bundle and exact UTF-8 prompt SHA-256, and optional observed default-branch tip `origin`. The admitted repository comes from the existing registry. The exact allowed ref table is `refs/review/head` at head, optionally also `refs/review/base` at base, matching `src/plangraph/spawner/prompt_input.py:172–204`. The Rust CLI validates the bounded regular file, sidecar and prompt, then constructs the existing launch card's `review_bundle` declaration with the scratch staged path, `sha256`, `prompt_sha256` and optional `origin`. Use the exact prompt bytes for transport and binding.

Stage into a disposable object store seeded from the admitted checkout, using the existing review transfer's bundle verification and no-ref fetch model (`prompt_input.py:207–235`). Verify exact commits and any prerequisite objects. Take the existing repository lock for shared object-store access, keep scratch data until dispatch acknowledges receipt, and remove it on every exit. A dry run may inspect the staged input in disposable scratch to measure scope. It creates neither shared refs nor seats. An inaccessible controller source checkout is supported from the admitted worker repository and its validated cached default-branch tip. A missing prerequisite, changed digest, or stale or unproven default-branch tip refuses before dispatch.

For collector replay the attended operator supplies an explicit directory with a versioned manifest JSON (base, head, manifest digest, expected part IDs, writer families and expected status), G4 joined result JSON, and retained per-run records. The manifest lists each relative regular file and its SHA-256. Refuse escaping paths, symlinks, digest changes, duplicate run IDs, wrong head and incomplete manifests. The collector reads this bundle without writing authoritative state. Live collection reads the same records from the existing state directory. Findings remain private. Compare normalized verdict, missing seats, unique scoped findings with severity and location, base/head and manifest digest. Attach aggregate counts only.

## Call paths

Direct `plangraph review` and `plan-order launch seat` build the same review arguments (admitted repo, explicit base/head, item scope, focus, state and wait/dry-run options) and call `review.rs::execute_with_reservation`. Refuse plan-order card overrides that cannot be represented by that command. Keep plan-order writer launch on its existing path. Materialize `--git-bundle FILE` before the existing freshness check, reachable-object scan and split measurement. `--no-fetch` uses the same canonical check against the admitted cached origin tip. Both direct and split starts still reach the existing registered review transfer path. Add `--collector-bundle` to `review --report`, delegating to the G4 join and existing renderer. Missing patch is the G4 typed input refusal. A still-running required seat stays pending. The affected launch inventory is E01, E02, E09, E14–E16. B05 and C05–C07 keep their current roles and D01 remains the existing landing consumer.

## Reuse

Use the registered review transfer producer and receiver contract in `prompt_input.py::review_bundle_input/review_transfer_steps`, the canonical Git freshness and split checks, the existing G4 validator and `review_part_report.rs::summarize`. Extend the already-public `pg_worker_core::finalize` module with a ref-neutral `scan_reachable_history(repo, head)` entry point. Factor the existing `rev-list --objects --no-object-names` plus `finalize_scan.rs::reachable` sequence out of `finalize.rs:171–174`, and call it from both finalization and review intake. Scan all reachable messages and blobs before remote transfer, reservation or dispatch, and fail closed on scan error. `workspace_bundle.rs::import_bundle` admits writer workspace refs and leaves scanning to its caller. Finalize's bundle verifier expects writer refs. Keep both existing contracts.

## Tests

- `review_operator_parity_launch_and_bundle` drives the canonical CLI and registered transfer with the head-only and head-plus-base layouts, then repeats the offline-source fixture pattern from `native_writer_placement_tests.rs:231–244`. Assert exact base/head, patch and prompt transfer. Tamper with the bundle digest, prompt digest and received bytes separately. Try wrong refs, a wrong cached origin tip and missing prerequisites. Require zero seat starts for each refusal.
- `review_operator_parity_refuses_unsafe_reachable_history` drives the compiled CLI with synthetic dirty historical content outside the clean reviewed delta, then a clean control. Assert typed refusal before reservation, transfer and dispatch, and prove the finalizer still uses the shared scanner.
- `review_operator_parity_collector_waits_for_required_seat` drives `review --report --collector-bundle` with passing, negative, pending, missing patch, wrong-head and repeated records. Assert the G4 outcome, exact finding aggregation and no approval publication by the report. The base command has no supported bundle input and no G4-backed parity.
- `review_operator_parity_uses_plan_order_entry` drives both compiled commands with a stale request and an oversized request. Require identical pre-admission stale refusal, then identical split dispatch and restart with the same part identities. Preserve existing plan-order writer launch and supported seat scope assertions.

## Non-goals

Gate authorization, native writer automatic review policy, manual repair authorization under D-l and migration of other projects' tooling are outside scope.

## Acceptance

Run the card tests. Before cutover, replay the attended owner's saved launch, bundle and collection cases through the CLI using an external evidence bundle. Require matching results for all captured cases and the pending/missing-input controls. The attended session then removes the verified scripts from active use and owns private deletion after preserving a reversible archive, under D-y. No corresponding tracked hand scripts exist on the recorded base. If the private inventory or parity evidence is unavailable, keep the affected caller in use and record the blocking case. Gate-affecting implementation paths carry `Gate-Edit: D-7247`. Any retirement of frozen Python code carries `Python-Edit: D-7250`.

## Write set

The card and tree name the complete implementation write set, including mapped documentation and tests. The card's check command is the local mechanical acceptance.

Ship with: none (CLI cutover uses the G3/G4 base, while item delivery also needs the G0b Keeper sink)
