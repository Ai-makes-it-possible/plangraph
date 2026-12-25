# LE-PACKAGE-CLAIM-FIRST

- plan_source. keeper item plangraph:LE-PACKAGE-CLAIM-FIRST (rule 2.12, D-3383). Source digest SHA-256 6ddd340c5eee2a77eff2e61a1001c899b7d8353da3fbae6aa343e8db6b73b773 (of the item block in the writer brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 861affaaf1f60ba73168214c0281070917c5a561483dd99b5ba60bbe3ce4239f
- tree SHA-256. 1012502e5389a15c31cd40d8ded08efc63a766092e7a70c62d6aa2ae71caa1b6
- evidence_after_deploy. None; the CI of the pull request is the evidence. No deploy step beyond the normal host sync.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A batch launch that the keeper refuses names every refused key with the keeper's reason.

## Decision sources

Most of the item is built. Read at the base:

- The feeder claims every member before it writes the card and the brief, drops a refused key, records `{"item_key", "reason"}` and picks again (`rust/plangraph-cli/src/feeder/workflow.rs::claim_batch` and the `batch_brief(&items, ..)` call after it; test `rust/plangraph-cli/tests/feeder_batches.rs::a_refused_seed_sends_the_tick_back_to_the_next_priority_not_the_batch_tail`).
- The batch-step driver claims before it starts a writer and starts none when any key is refused (`rust/pg-spawnd/src/step_runner.rs::attempt_step`, `native_batch_services.rs::Services::claim_new`; test `native_batch_services_tests.rs::native_batch_claim_replays_and_releases_only_acknowledged_epochs`).

Missing: `claim_new` answers only "claim-batch refused at least one item or granted another base". The keys and reasons are lost, also on the replay ("batch claim previously refused").

- Decided: the batch stays all or nothing. No partial brief is built here.
- Decided: the hand launcher scripts outside this repository are not part of this item.

## State and ownership

`ClaimRecord::Refused` in `native_batch_services.rs` gets `reasons: Vec<String>` with `#[serde(default)]`, so a saved `{"status":"refused"}` still reads.

One entry per refused row, in request order: `<key> <error>: <msg>` from the keeper row (`error`, `msg`), `<key> granted on another base <sha>` or `<key> lease already expired`. Decided: control characters become spaces and one entry is at most 200 characters.

The error text is `claim-batch refused: <entry>; <entry>`. The replay is `batch claim previously refused: <entry>; <entry>`, without the colon part for an old record with no reasons.

A release that cannot be confirmed does not lose the list: the error is `claim-batch refused: <entry>; <entry>; claim release could not be confirmed`, and as today no claim file is saved, so the same request key is retried.

## Call paths

- E1. `step_runner.rs::attempt_step` (State::Claim) -> `native_batch_steps_actions.rs::claim` -> `native_batch_services.rs::Services::claim` -> `claim_new`.

## Reuse

`ordered_rows`, `release`, `save_claim` and the fake `pg` script fixture of `native_batch_services_tests.rs`. The release of granted keys stays as it is.

## Tests

- X1. E1, changed. cargo target pg-spawnd::native_batch_services::tests::a_refused_batch_claim_lists_each_key_with_its_reason. Asserts B1's list: a fake keeper grants one key, refuses one with `stale` and a message, and grants one on another base; the error holds both refused keys with their reasons and not the granted one; with a `release` that fails and a `show` that still holds the grant, the error holds the same two entries and the release failure. Fails on the base.
- X2. E1, changed. cargo target pg-spawnd::native_batch_services::tests::a_replayed_refusal_repeats_the_list_and_reads_an_old_record. Asserts B2's replay: the second `claim` repeats the list, and a claim file `{"status":"refused"}` answers `batch claim previously refused`. Fails on the base.

The test target path follows how the module is mounted (`native_writer_host.rs`); use the path `cargo test -p pg-spawnd -- --list` shows.

## Non-goals

No change of the feeder, of the keeper or of what is refused. No partial launch.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A refused batch launch names each refused key and why. | X1 |
| B2 | E1 | A replay says the same, and old claim files still read. | X2 |

The card's `check_cmd` passes.
