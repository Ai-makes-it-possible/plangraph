# MERGE-NAMES-THE-PROOF-OF-EVERY-DONE-POINT

- plan_source. keeper item plangraph:MERGE-NAMES-THE-PROOF-OF-EVERY-DONE-POINT. Source digest SHA-256 2f2e496f819d5bf164852ce8e1750233e6b18d7fb3e74a575053740a03b888d1 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 23a71af2972f739da3c566b184c174a2f8aafb3d1b2320a6fb87ef5c21563717
- tree SHA-256. 29d35bf9fb7fbbf43289a69da038f933ca351e31c2af7dc9bad8ae681bf307fd
- evidence_after_deploy. After the rollout, a test item whose `Plan-Item` trailer stands only in a pull request body, without a proof file, stays open after its landing with a `Missing after PR` line, and a test item without a `Live:` clause and with every point proved closes from its landing.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A pull request shows every done point of each item with its proof, and Keeper closes an item from a merge only when every point has one.

## Decision sources

The done text is the field `done_criteria` of the Keeper item. The claim is the trailer `Plan-Item` or `Plan-Item-Part`, read as Keeper reads it (all trailing trailer paragraphs). The proof is the file `done.d/<project>/<ID>.toml` of the judged commit.

A first version of this gate was written and taken out again before it landed: commit `b2172e7d`. Its whole code, tests and text are at `b2172e7d~1`. **Restore it from there**, then change only what the decisions below say. Restore: `rust/worker-core/src/done_proofs.rs`, `rust/pg-policy/src/done_proofs.rs`, `rust/pg-policy/tests/done_proofs.rs`, `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/part_note.rs`, and the hunks of `b2172e7d` in the other files of the write set (read them with `git show -R b2172e7d -- PATH` and apply by hand: main has moved).

Decided, to close the ways past that stopped the first version:

1. **Keeper is the authority.** The gate before the merge is early feedback. `delivery.rs::delivery_proofs` (`delivery.rs:166`) accepts a landing as delivery of an item only when the proof file at that merge commit covers every point of the item's current `done_criteria`. It applies on both branches of the function (frozen and not frozen), to every landing Keeper found, also one found through pull request metadata. Without a snapshot, or for an item the snapshot lacks, E1 and E2 check only the points the file lists and print `warning: <key>: completeness not checked`; only Keeper then refuses an omitted point. Otherwise the close is refused with `done_points_unproved: <points>`, and the part note writes one line `Missing after PR #n: <point>` per point. So a skipped gate, a commit without a snapshot and a trailer added in a pull request body all end the same way. A named close that carries an operator or owner decision id is not filtered.
2. **No source parser.** Drop `done_proofs/definitions.rs`. A proof `path::name` holds when the file exists in the commit and, one of its lines that starts outside every comment (`//` and `/* */`, nested in Rust; `#` in Python) and every string literal (Rust raw and multi-line strings, TypeScript template literals, Python triple quotes), trimmed: in `.rs`, starts a `fn name(` or `fn name<` after optional `pub`, `pub(..)`, `async`, `unsafe`, `const`; in `.py`, starts `def name(` or `async def name(`; in `.ts` or `.tsx`, starts `test("name"` or `it("name"` with either quote. Of `a::b::name` only `name` is looked up. Any other file type is refused. The gate guards against mistakes; a forged proof is the reviewer's finding, and the reviewer gets the file.
3. **No date.** Drop `REQUIRED_SINCE`. The rule is on when the base commit (for Keeper: the first parent of the merge commit) holds `done.d/README.md`. A range cannot switch it off.
4. **Keeper reads no Git under its lock.** `done_proofs::judge(text, read)` is one pure function over a closure that reads a file of the commit. The gate passes `git show`; Keeper passes the object reader and keeps, per landing and claimed key, the point texts that hold. On the frozen path `observations.rs::warm_landings` fills them after `_warm_landings`, for the delivery commits and those found through pull request metadata. On the other path the `delivery_proofs` hook reads them for the commits `_merged_work_commits` returns, before it hands them on to the write transaction. A landing without facts is unavailable and is tried again.
5. `trailer_values` moves back to `pg_worker_core::done_proofs`, declared `pub mod` so the other crates reach it; the copy in `deploy_snapshot/objects.rs` is deleted.
6. A point marked `live` holds only when it stands at or after the `Live:` clause of the item's done text (`evidence_types.py::_LIVE_CLAUSE_RE`); elsewhere it is unproved. Keeper's existing rule for that clause keeps the item open until its live row; no new probe.

## State and ownership

The proof file belongs to the writer of the pull request. Keeper owns the note lines; `part_note.rs` adds them in one transaction guarded on state, epoch and an unchanged done text, and adds no line twice. An unreadable repository refuses with `evidence_unverified`; it is never read as "nothing is missing". No new table, lock or timer.

## Call paths

- E1. `pg-policy --done-proofs BASE HEAD`, also run by `--plan-item-trailers` (the commit gate calls it from `tools/ci_commit_gate.py:652`, which does not change) and by the language check `main.rs::run`.
- E2. `plangraph review` (`review.rs::execute_range`) and the spawner's writer review (`native_writer_review.rs`, the function that builds the review prompt).
- E3. Keeper `close_merged_auto`: `classify.rs::classify`, `delivery.rs::delivery_proofs`, `part_note.rs`.

`pg-policy --done-proofs-draft KEY` prints the file with every point marked `missing`.

## Reuse

`done_proofs::points` splits the done text (restored; do not write a second splitter). The helpers `transaction`, `append_note` and `wrap` now live in `python/review_return.rs:102-200`: make them `pub(super)` and use them from `part_note.rs`. The paperwork list in `claim_landings.rs:160` gains `done.d/`: a proof file alone delivers nothing.

## Tests

The restored tests of `rust/pg-policy/tests/done_proofs.rs` stay, except `an_unknown_item_warns_and_old_commits_are_not_checked`, whose date half becomes X3. Restore the two review tests of `b2172e7d~1` in `review_cmd.rs` and `review_part.rs`.

- X1. E1, changed. cargo target pg-policy::done_proofs::a_point_without_proof_is_refused_by_name_and_passes_as_a_part. Asserts B1's refusal with item and point, and the same head passing as a part.
- X2. E1, changed. cargo target pg-policy::done_proofs::a_path_or_test_that_does_not_exist_is_refused. Asserts B1's refusal of a missing path, a missing test and a name that stands only in a line or block comment, in Rust and TypeScript, or only on a declaration-shaped line inside a Rust raw string or a TypeScript template literal.
- X3. E1, changed. cargo target pg-policy::done_proofs::the_rule_is_on_only_when_the_base_holds_the_folder. Asserts B1's switch from the base commit, with a head that removes the folder still judged.
- X4. E1, changed. cargo target pg-policy::done_proofs::a_changed_done_text_is_refused. Asserts B1's word for word comparison, and without a snapshot an incomplete file passing with the warning.
- X5. E2, changed. cargo target plangraph-cli::review_cmd::a_refused_done_point_claim_reaches_no_seat. Asserts B2's refusal before any seat.
- X6. E2, changed. cargo target plangraph-cli::review_part::review_question_shows_the_done_point_proofs_of_the_range. Asserts B2's file in the question.
- X7. E3, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::scope::tests::an_unproved_point_keeps_the_item_open_with_the_rest_in_its_note. Asserts B3's refused close and note lines for a landing with `Plan-Item` and a `missing` point, with no proof file, and with an omitted point, on the frozen and the other path, also for a merge found through pull request metadata.
- X8. E3, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::scope::tests::a_complete_item_closes_without_a_session. Asserts B3's live case: an item with a `Live:` clause, every point proved or `live`, stays open on its landing without the live row and closes once that row is recorded; a `live` mark outside the clause is unproved.
- X9. E3, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::scope::tests::a_merge_before_adoption_closes_as_before. Asserts B3's unchanged close without `done.d/README.md`.

## Non-goals

No new close path, no change of `tools/`, `src/` or a workflow, no new live probe, no judging of whether a test is strong enough.

## Open for the implementer

How comments and literals are found. Default: one small scanner in `done_proofs` that keeps line breaks, no parser crate.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | `Plan-Item` with an unproved, unknown or reworded point is refused and names item and point; without a snapshot only listed points are judged. | X1 X2 X3 X4 |
| B2 | E2 | A refused range gets no review; a passing one shows its proof files to the reviewer. | X5 X6 |
| B3 | E3 | Keeper closes only a fully proved item and writes the rest of the others into their notes. | X7 X8 X9 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
