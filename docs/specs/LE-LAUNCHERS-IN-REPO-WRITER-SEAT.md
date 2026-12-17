# LE-LAUNCHERS-IN-REPO-WRITER-SEAT

plan_source: PLAN-pipeline-2026-12-17.v1.1.md §3.6 C5, §7, §12 D-z and D-7251 and MAP2-plan-to-keeper.md
base commit: green main containing G4, or its pushed head per D-7251. Repository inspection pinned to 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: fbbd9860cd870e604ad4d6ab81929349b74891e1b40f8c98e720335eb11ee492
tree SHA-256: bc0c9d17be46ee118bb07b3b33a84e51c55ecbf30ce21d3c7dad573c48742baf
evidence_after_deploy: redacted hand-to-CLI parity and cutover summary

## Objective

Run the recorded attended launch, Git bundle and collector cases through plangraph review before retiring the replaced hand tools.

## Decision sources

- Accepted plan §3.6 C5, §7 and §12 D-z. MAP2 §1 names G4 REVIEW-PARTS-JOINED-VERDICT-COUNTS-FOR-LANDING as predecessor for collector parity. R3 §1 identifies CLI freshness, exact head and seat routing. Attended priorities rank 15 names the private launch, bundle and collector inventory. Plan reviews r1–r3 require parity before deletion.
- Start on green main after G4 lands, or stacked on its pushed accepted head under D-7251. G4 owns the authoritative split manifest, joined result and validation bound to head, patch and brief. Its digest and result may be consumed only through its landed or stacked validator. Rebase and review this delta when the predecessor changes. `0effe4905` on attended alpha is the plan-order CLI implementation to cherry-pick or reuse when already in the predecessor. `781370df4` on pushed alpha provides the attended skill cutover, applied only after parity. Carry only the matching launcher, entry dispatch, tests and docs from those commits.

## State and ownership

The attended operator supplies the review checkout, literal full head and declared base. The existing bundle exporter supplies a Git bundle with a single allowed revision ref. Use an admitted repository entry from the existing repository registry to verify and import objects. Import writes no branch, never runs on dry run, and preserves existing transfer/content checks. Use the existing per-repo lock and disposable checkout only. Mismatched revisions, oversized bundles and missing prerequisites leave no seat or approval. Keep the bundle immutable for retry and let the existing spawner own the seat identity and retry state.

For collector replay the attended operator supplies an explicit directory with a versioned manifest JSON (base, head, manifest digest, expected part IDs, writer families and expected status), G4 joined result JSON, and retained per-run records. The manifest lists each relative regular file and its SHA-256. Refuse escaping paths, symlinks, digest changes, duplicate run IDs, wrong head and incomplete manifests. The collector reads this bundle without writing authoritative state. Live collection reads the same records from the existing state directory. Findings remain private. Compare normalized verdict, missing seats, unique scoped findings with severity and location, base/head and manifest digest. Attach aggregate counts only.

## Call paths

Use plan-order CLI launch and `review.rs::execute_with_reservation` for direct, large and remote cases. Add `--git-bundle FILE` as materialization before existing freshness and route admission. Reject `--git-bundle` with `--no-fetch` because the reused importer fetches origin first. Dry run reports the bundle requirement without importing. Add the collector-bundle input to `review --report`, delegating to the G4 join then the existing report renderer. A missing patch is the typed G4 input refusal. A still-running required seat remains pending, no PASS or approval. Inventory E01, E02, E09, E14–E16 cover launch/retry, and B05, C05–C07 and D01 cover join/history/landing. This item carries existing E01 launch and read-only report inputs through those paths. No policy change or parallel approval path.

## Reuse

Use `rust/worker-core/src/workspace_bundle.rs::import_bundle`, `review_git.rs::resolve_and_check_fresh`, `review_join.rs::write_approval`, `review_part_report.rs::summarize`, and the current exact-head validation. `review-pack` produces navigation evidence and cannot substitute for Git bundle verification. No independent parser for review verdict prose.

## Tests

- `review_operator_parity_launch_and_bundle` runs the real review CLI with synthetic unpushed pinned head, bundle and a controlled spawner. Assert admissible route and exact base/head match the hand fixture. A wrong head, foreign ref or bundle without required objects yields zero dispatch.
- `review_operator_parity_collector_waits_for_required_seat` drives `review --report --collector-bundle` with passing, negative, pending, missing patch, wrong-head and repeated records. Assert the G4 outcome, exact finding aggregation and no approval publication by the report. The base command has no supported bundle input and no G4-backed parity.
- `review_operator_parity_uses_plan_order_entry` drives the cherry-picked plan-order launcher and canonical review command through a restart/retry fixture with exact head and same part identities. Preserve existing plan-order launch and seat scope regression assertions.

## Non-goals

Gate authorization, native writer automatic review policy, manual repair authorization under D-l and migration of other projects' tooling are outside scope.

## Acceptance

Run the card tests. Before cutover, replay the attended owner's saved launch, bundle and collection cases through the CLI using an external evidence bundle. Require matching results for all captured cases and the pending/missing-input controls. The attended session then removes the verified scripts from active use and owns private deletion after preserving a reversible archive, under D-y. No corresponding tracked hand scripts exist on the recorded base. If the private inventory or parity evidence is unavailable, keep the affected caller in use and record the blocking case. Gate-affecting implementation paths carry `Gate-Edit: D-7247`. Any retirement of frozen Python code carries `Python-Edit: D-7250`.

## Write set

The card and tree name the complete implementation write set, including mapped documentation and tests. The card's check command is the local mechanical acceptance.

Ship with: none (collector depends on G4 and hand tooling retirement has a separate acceptance)
