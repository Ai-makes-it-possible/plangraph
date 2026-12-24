# LE-NATIVE-WRITER-GATE-SCANS-FROM-RUN-BASE-NOT-REMOTE-HEAD

- plan_source. Keeper item plangraph:LE-NATIVE-WRITER-GATE-SCANS-FROM-RUN-BASE-NOT-REMOTE-HEAD with its incidents of 2026-12-16; SHA-256 of its title line 0ba66af3d74204438287e8d46263f607f7b278984776ec88b79ac86dba2a1f32.
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 052ab2a6a42c26f168588f7c98252ace2a4d04756e261629427d342d10047acf
- tree SHA-256. a206df30021f033f2d8eb196a266e9728925988a2cafe98414c859c1f19e3332
- evidence_after_deploy. After the install: a `pg-spawnd resume` of a native run whose branch on origin already carries an off-brief commit, with a brief-conforming commit on top, ends `completed` with that commit pushed.

## Dispatch prerequisites

- Held at dispatch false

## Objective

The native writer's Plan-Item scope check judges only commits the writer made: a commit that origin already has, or that a merge operand brought in, never blocks a push.

## Decision sources

- Today `rust/pg-spawnd/src/head_gate.rs::check_item_trailers` scans `base..head` and excludes only `refs/remotes/origin/main`, so a resumed run refuses its own published ancestors and a merge writer refuses imported commits.
- Published means: reachable from a branch head that `git ls-remote --heads origin` reports, when that head is itself in `base..head`. Local tracking refs are not trusted.
- Imported means: reachable from this run's operand pin, `refs/plangraph/native/<run id>/merge-other` (`rust/pg-spawnd/src/native_writer_merge.rs::Host::merge_pin`), also when the operand was never pushed. The caller passes that one ref; the pin of another run exempts nothing.
- Decided: ask origin only after the plain scan has found a violation, then scan once more with the exclusions. A passing gate makes no network call. When origin cannot be read, keep the first refusal.
- Decided: `git ls-remote` runs under `pg_worker_core::host_command::output` with a limit of 30 seconds, not under `head_gate::git`, which has none. A timeout counts as an origin that cannot be read.
- Decided: only the native writer's run gets the exclusion. `head-gate` (`head_gate.rs::execute`) and `external_run.rs` keep today's scan: a Claude writer pushes its own commits, so there origin would hide the commits the gate is there to judge.
- Decided: no `--first-parent`. Exact exclusion covers the merge incidents and keeps unpublished side-branch commits checked.
- Decided: the launch refusal `stale base` of the incident of 2026-12-16T23:21Z needs no change. A card with `merge: {base, other}` skips `admit_review_main` (`rust/pg-spawnd/src/native_writer_host.rs`, the `merge_other` branch).

## State and ownership

No state. The check reads refs and writes nothing.

## Call paths

- E1. New `head_gate::run_native_with`: the arguments of `run_with`, the operand ref (`Option<&str>`) and the origin limit. `native_writer_review.rs::checks_run` calls it instead, with the pin of a merge run and none otherwise. Only it excludes published and imported commits; `run` and `run_with` stay as they are.

## Reuse

`head_gate::git` for every local git call. `Gate` keeps its fields. Split the scan into a helper that takes the excluded revisions and returns the first violation, and call it twice at most.

## Tests

All build a bare origin in a temp directory, in `rust/pg-spawnd/src/head_gate_tests.rs`. X1 to X4, X7 and X8 call `run_native_with`.

- X1. E1, changed. cargo target head_gate::tests::a_published_off_brief_ancestor_does_not_block_a_new_commit. Asserts B1's pass: the off-brief commit is on an origin branch, the new commit names an assigned key.
- X2. E1, changed. cargo target head_gate::tests::commits_merged_from_a_published_head_are_not_the_writers. Asserts B1's pass for a merge commit with an assigned key over an origin branch that names another key.
- X3. E1, changed. cargo target head_gate::tests::commits_of_the_merge_operand_pin_are_not_the_writers. Asserts B1's pass with the operand only under the pin `refs/plangraph/native/run-x/merge-other`, which is passed in.
- X4. E1, preserved. cargo target head_gate::tests::an_off_brief_commit_above_the_published_head_is_still_refused. Asserts B2's refusal naming the new commit.
- X5. E1, preserved. cargo target head_gate::tests::head_gate_rejects_plan_item_outside_brief_and_excludes_imported_upstream_commits. Asserts B2's unchanged behaviour without an origin remote.
- X6. E1, preserved. cargo target head_gate::tests::the_plain_gate_still_refuses_a_published_off_brief_commit. Asserts B2's refusal by `run_with` of a commit that an origin branch already has.
- X7. E1, preserved. cargo target head_gate::tests::a_stalled_origin_keeps_the_first_refusal. Asserts B2's refusal with `remote.origin.uploadpack` set to a command that sleeps and a limit of one second.
- X8. E1, preserved. cargo target head_gate::tests::the_pin_of_another_run_exempts_nothing. Asserts B2's refusal of an off-brief commit that only the pin of run-y reaches, with the pin of run-x passed in.

## Non-goals

No change to the other gates or their base. No change to `pg-hook`, to launch admission or to Python.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Published and imported commits do not refuse the native writer's gate. | X1 X2 X3 |
| B2 | E1 | An off-brief commit the writer made and origin does not have is refused, and the other callers refuse as before. | X4 X5 X6 X7 X8 |
