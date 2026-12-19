# LAND-SETTLE-WIRED-INTO-MERGE-LAND

- plan_source. Keeper item `plangraph:LAND-SETTLE-WIRED-INTO-MERGE-LAND` and the D-7289 trunk and merge-queue decision.
- base commit. 2446a4e361a83fc0e3b630b50490ec8d083d2776
- card SHA-256. 46328881603c1cf89fc2198fd93c1758f1670a2064645bc436734db7b0a73a6c
- tree SHA-256. 4e72295fccdfd0afe3ffc62323051b9c5e727ae6f61b2a552d10252e6d29f9ba
- evidence_after_deploy. Record the merged PR, its head and exact merge, the host rollout readback and Keeper close outcome. Track the ten-minute merge-to-rollout-and-close target on the configured hosts.

## Objective

Finish each merge-queue PR after rollout using the existing native finish and Keeper close commands.

## Decision sources

D-7289 replaces the proposed train settlement wiring with the native merge-queue finish, `plangraph land-train finish` (`rust/plangraph-cli/src/land/finish.rs::finish`). GitHub owns merging the queued candidate. The attended landing session records rollout evidence and runs native finish as documented in `skills/attended-implementer/references/landing.md`. The ended rule 3.64 hold is dropped from this contract.

## State and ownership

Native finish reads the GitHub PR and its merged commit and checks that the exact merge is on main before creating or resuming the GO row. The PR head remains the identity used for CI and delivered-item evidence. A resumed row must bind the same merge, including when its data PR is still open. The data repository owns the durable GO row. The installed host-sync unit installs main and rollout readback precedes the finish invocation. Keeper owns item closure. The attended landing session owns cleanup of clean idle worktrees.

## Call paths

Run `plangraph land-train finish` with the exact merged PR and previous main. Use dry-run before authorized apply. On apply, the existing finish command records the GO row, waits for its data PR, attaches deploy receipts and invokes `plangraph merge-close`. A refusal to verify the merge leaves those effects pending.

## Reuse

Keep the existing GO row validation, data PR resumption and Keeper close pass in `land/finish.rs`, `land/finish_resume.rs` and `land/finish_close.rs`.

## Tests

- `finish_refuses_merge_outside_main_before_settlement` drives native finish with a merged PR whose exact merge diverges from main, then with main containing the merge. Require refusal before any GO or Keeper change, and allow the confirmed merge to continue.
- `finish_refuses_a_saved_row_for_a_different_merge` drives a rerun with a GO row for the same PR head and an earlier merge identity. Require refusal before deploy evidence or Keeper closure. Preserve the existing resume and deploy-failure tests in `land/finish_resume_tests.rs`.

## Non-goals

Train-specific settlement, changes to merge authority or deploy approval, and the ended router hold are outside this work.

## Acceptance

Run the native finish regression tests and the existing resume tests. The operator reads back the new main on the configured hosts and runs the documented command for the merged PR.
