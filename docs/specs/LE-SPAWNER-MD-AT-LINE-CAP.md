# PIPELINE-SPAWNER-DOC-CAP-RECHECK

plan_source: PLAN-pipeline-2026-12-17.v1.1.md §3.6 C3, §7 and MAP2-plan-to-keeper.md
base commit: main at 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: af296badea3f481749ea6f865298c6d61ee0d4aa745d3188fab765e044918b68
tree SHA-256: 0e29381b57e58ee4d8888ace5d84965c48d28db67ab153fe0d750c5fa65e0382
evidence_after_deploy: exact measured main commit, effective cap, count and the existing file-size check summary

## Objective

Verify and record the tracked spawner guide's line count against the existing effective cap.

## Decision sources

- Accepted plan §3.6 C3 and §7, MAP2 §3, attended priorities rank 10, and plan reviews r1–r3. Main already contains `f687445b9`, which moved the risk assessment to `docs/operations/spawner-risk-assessment.md`. The dispatch batch at `keeper-batch-rest.v1.yaml:285–304` creates the read-only operator task PIPELINE-SPAWNER-DOC-CAP-RECHECK, correcting LE-SPAWNER-MD-AT-LINE-CAP. Before dispatch, point the new item's `design_ref` to this reviewed file and select the new card key. `src/plangraph/keeper/item_fields.py:48–53` permits a repository-relative reference to the reviewed filename.
- Start on main at the recorded base. The plan's 655 is a prior measurement. The recorded base has 656 lines. `tools/check_file_size.py::DOC_CAPS` sets 728 for this file, `DOC_HEADROOM` reserves 60, and the effective limit is 668. Neither the baseline nor allow file exempts the guide on the recorded base.

## State and ownership

Git supplies the measured tree and policy blobs. The verification owner attaches the exact commit, measured lines, limit, remaining headroom and the gate's final line to the keeper result. No repository write, baseline update, lease or live effect occurs. A failed gate leaves only a failed receipt. Repeat the read on the same revision if the checkout moves.

## Call paths

Drive the existing tracked-file gate with `--head` and `--doc-headroom` against the pinned tree. `tools/check_file_size.py:372–389` binds the read-only tree and enables the reserve explicitly. Count using the gate's `splitlines` convention, including a final line without a newline. Verify the guide specifically against the effective bound even if another offender would also fail the gate.

## Reuse

Reuse `tools/check_file_size.py::count_lines` and its committed-tree measure. The landed risk-assessment move is the existing fix. The acceptance command is read-only and uses frozen Python as an existing checker.

## Tests

- `spawner_guide_current_main_within_effective_cap` is the named acceptance replay of the checker on the recorded main tree. It passes on current main by design.
- `spawner_guide_historical_over_cap_is_rejected` replays the same checker in a temporary Git repository with synthetic guide blobs and the unchanged policy. Run with `--head` and `--doc-headroom` for both trees. Require success at 668 and a nonzero exit naming the 668-line doc cap at 669 (`tools/check_file_size.py:303–309`).

## Non-goals

Changing the line budget, adding an exception or introducing another documentation move is outside this verification.

## Acceptance

Run `python3 -B tools/check_file_size.py --head 9b942c361cfe597f91bce5c4d73be8ab06c5d430 --doc-headroom`, confirm the effective cap is 668 and record the exact line count and checker summary in the operator item's evidence. The recorded revision has 12 lines of headroom.

## Write set

The card and tree are empty of write paths for this verification.

Ship with: none (read-only verification on the recorded main revision)
