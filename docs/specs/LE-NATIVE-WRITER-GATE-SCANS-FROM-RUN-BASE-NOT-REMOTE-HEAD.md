# LE-NATIVE-WRITER-GATE-SCANS-FROM-RUN-BASE-NOT-REMOTE-HEAD

- plan_source. Keeper item plangraph:LE-NATIVE-WRITER-GATE-SCANS-FROM-RUN-BASE-NOT-REMOTE-HEAD with its incidents of 2026-12-16; SHA-256 of its title line 0ba66af3d74204438287e8d46263f607f7b278984776ec88b79ac86dba2a1f32.
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. ce9e4ca2588c9a2b1367d5731e0f5b998cf0aba577493f2efbfe22c7c5b82b13
- tree SHA-256. dc22bc004a22d575bf7d48ef9a7d99f1ef25e54e8d3fb1b4dd35a136529ae589
- evidence_after_deploy. After the install: a `pg-spawnd resume` of a native run whose branch on origin already carries an off-brief commit, with a brief-conforming commit on top, ends `completed` with that commit pushed.

## Dispatch prerequisites

- Held at dispatch false

## Objective

The native writer's Plan-Item scope check judges only commits the writer made: a commit that origin already has, or that a merge operand brought in, never blocks a push.

## Decision sources

- Today `rust/pg-spawnd/src/head_gate.rs::check_item_trailers` scans `base..head` and excludes only `refs/remotes/origin/main`, so a resumed run refuses its own published ancestors and a merge writer refuses imported commits.
- Published means: reachable from a branch head that `git ls-remote --heads origin` reports, when that head is itself in `base..head`. Local tracking refs are not trusted.
- Imported means: reachable from a ref under `refs/plangraph/native/*/merge-other` (the operand pin of `rust/pg-spawnd/src/native_writer_merge.rs::prepare_merge_clone`), also when the operand was never pushed.
- Decided: ask origin only after the plain scan has found a violation, then scan once more with the exclusions. A passing gate makes no network call. When origin cannot be read, keep the first refusal.
- Decided: only the native writer's run gets the exclusion. `head-gate` (`head_gate.rs::execute`) and `external_run.rs` keep today's scan: a Claude writer pushes its own commits, so there origin would hide the commits the gate is there to judge.
- Decided: no `--first-parent`. Exact exclusion covers the merge incidents and keeps unpublished side-branch commits checked.
- Decided: the launch refusal `stale base` of the incident of 2026-12-16T23:21Z needs no change. A card with `merge: {base, other}` skips `admit_review_main` (`rust/pg-spawnd/src/native_writer_host.rs`, the `merge_other` branch).

## State and ownership

No state. The check reads refs and writes nothing.

## Call paths

- E1. New `head_gate::run_native_with`, same arguments as `run_with`, which `native_writer_review.rs::checks_run` calls instead. Only it excludes published and imported commits; `run` and `run_with` stay as they are.

## Reuse

`head_gate::git` for every git call. `Gate` keeps its fields. Split the scan into a helper that takes the excluded revisions and returns the first violation, and call it twice at most.

## Tests

All build a bare origin in a temp directory, in `rust/pg-spawnd/src/head_gate_tests.rs`. X1 to X4 call `run_native_with`.

- X1. E1, changed. cargo target head_gate::tests::a_published_off_brief_ancestor_does_not_block_a_new_commit. Asserts B1's pass: the off-brief commit is on an origin branch, the new commit names an assigned key.
- X2. E1, changed. cargo target head_gate::tests::commits_merged_from_a_published_head_are_not_the_writers. Asserts B1's pass for a merge commit with an assigned key over an origin branch that names another key.
- X3. E1, changed. cargo target head_gate::tests::commits_of_the_merge_operand_pin_are_not_the_writers. Asserts B1's pass with the operand only under `refs/plangraph/native/run-x/merge-other`.
- X4. E1, preserved. cargo target head_gate::tests::an_off_brief_commit_above_the_published_head_is_still_refused. Asserts B2's refusal naming the new commit.
- X5. E1, preserved. cargo target head_gate::tests::head_gate_rejects_plan_item_outside_brief_and_excludes_imported_upstream_commits. Asserts B2's unchanged behaviour without an origin remote.
- X6. E1, preserved. cargo target head_gate::tests::the_plain_gate_still_refuses_a_published_off_brief_commit. Asserts B2's refusal by `run_with` of a commit that an origin branch already has.

## Non-goals

No change to the other gates or their base. No change to `pg-hook`, to launch admission or to Python.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Published and imported commits do not refuse the native writer's gate. | X1 X2 X3 |
| B2 | E1 | An off-brief commit the writer made and origin does not have is refused, and the other callers refuse as before. | X4 X5 X6 |
