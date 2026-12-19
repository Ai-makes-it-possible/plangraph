# LAND-SETTLE-WIRED-INTO-MERGE-LAND

- plan_source. Keeper item `plangraph:LAND-SETTLE-WIRED-INTO-MERGE-LAND`; existing spec at `5ecec26ea` on lane `sol/dec4-s01-train-release-followup-fix-0701`.
- base commit. c4fac016f53388403c4d5daf184d54ef59524558
- card SHA-256. 16de8ba8a061f207ab1403e2821d2b589118bfe1dc866c16ccecfbaa3368f2ed
- tree SHA-256. 227af12c258b7394f0b2aa53997fa14ef047e0ec9b2752c546e965d3a724c08f
- evidence_after_deploy. The brief gives ten minutes from merge to verified deployment on all three configured hosts, Keeper close and writer stop; capture exact merge and terminal proofs per step.

## Objective

Carry the existing settlement design forward. Its Rust settle CLI prerequisite LAND-RESUMABLE-AFTER-MERGE has candidate commits in history (including `394ccce58` and `bf97d6dc1`), but `rust/plangraph-cli/src/land/cli.rs::run_inner` has no settle branch at this base. The prior lane spec is the source for the exact-train and moved-head protections.

## Decision sources

- Confirm whether to land LAND-RESUMABLE-AFTER-MERGE then port the old landing caller, or retire its train-specific wiring under D-7266 and target the main merge-queue settlement owner. DEFAULT review the existing native `land/finish.rs::finish` and close path for duplication before reviving the train port.
- The previous design reads the frozen train and included part identities from the fenced Keeper merge-lock journal (`src/plangraph/keeper/store_merge_locks.py`). The pending command path is `tools/merge_batch_land.py::settle_train`; `cmd_land` calls it after merge. Effective PR head is independent of the frozen part head. Writer record and head come from Keeper/spawner evidence, never PR prose.
- Rule 3.64(8) in `plangraph-data:router/DECISIONS.md:128` records that D-6578 already ended the slowdown. DEFAULT retain the settlement's terminal record for existing consumers and omit a new router hold consumer; alternative requires a fresh ruling naming a live hold and owner. No hold activation is authorized here.

## State and ownership

Bind init and state atomically to repository, exact merge, train and frozen included parts under the existing fence. The Rust settlement command owns per-part close, host and writer proof. Before making a claim about the terminal cursor, compare durable results and verify exact merge read-back. A moved PR stays open, a failed deploy remains pending, and resumption rereads side effects before repeating. Closure of an affected writer or item requires scoped positive proof.

## Call paths

If retained, both production land and resume must call the same native orchestration. Port `tools/merge_batch_land.py::settle_train` and `::cmd_land` steps to Rust, then delete the replaced Python including its folded PR close path. Under D-7207 the previous lane spec's proposal to add Python orchestration cannot be implemented. Reuse only surviving independent helpers or existing native equivalents. Identify the definitive Rust entry point and exact source files at the first base carrying the prerequisite.

## Reuse

Carry forward the prior lane's init identity, write-safe close, Keeper cursor and terminal evidence contract. Inspect `rust/plangraph-cli/tests/landing_settlement.rs` for the existing real settlement regression and guarded lane cleanup. Retain coverage when removing Python.

## Tests

`land_retry_resumes_rust_state_after_forge_merge_before_cleanup` drives the confirmed real command and retries after interruption just after merge and before cursor acknowledgment. Require one merge and one terminal close/cleanup with retained host and writer proof. `settlement_keeps_pending_on_moved_part_or_incomplete_proof` adds racing PR, failed deploy and incomplete host cases; denial precedes final cursor. The base has the legacy Python cursor and lacks the required Rust settle command.

## Non-goals

Changes to merge authority, router hold resurrection and new deploy approval sources are outside the resumption task.

## Acceptance

Reuse the prior lane at its named commit when the operator selects the train path. Rebase and size the Rust write set after the prerequisite and after PR #1449's relevant landing tranche. If retargeted, record the replacement key and entry point before authorizing changes.
