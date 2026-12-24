# LE-WRITER-LAUNCH-FIXTURE-INPUT-MANIFEST

- plan_source. keeper item plangraph:LE-WRITER-LAUNCH-FIXTURE-INPUT-MANIFEST (coordinator lesson C56, 2026-12-03). Source digest SHA-256 24cd46f95c2d663c18ac9a46de40f25bcb8e84e4bb5e23ce862b5d32832274da (of the item block in the writer brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 027cb209f4fe1d9130e13fc9bc9f8f57332cc14baf9e60240ba3949d745e5678
- tree SHA-256. 76563cdf901513f3f8e78467f6a2c0293e83eaca1a06566e9c8d1a8f7da1e5e5
- evidence_after_deploy. None; the CI of the pull request is the evidence. No deploy step beyond the normal host sync.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A native writer launch that names inputs from outside its Git head starts only when every one is on the executing host with the named content.

## Decision sources

- A sealed Git head does not carry inputs stored outside Git; a sealed verification failed on two such inputs (lesson C56).
- Nothing at the base reads such a list. `rust/pg-spawnd/src/lane_admit.rs` is the one admission that runs on the executing host before a native writer run exists (`src/plangraph/spawner/overflow.py` calls `lane-admit` in `native_spawn`). No Python changes.
- Decided: the list is a field of the launch card. A card without it is admitted as before.
- Decided: "sanitized" means that `pg_worker_core::redact::redact` returns the fixture text unchanged.

## State and ownership

Card field `required_inputs`: an array of at most 32 entries.

```json
{"path": "docs/rollout.md", "sha256": "<64 hex>"}
{"path": "/srv/procedure.md", "sha256": "<64 hex>",
 "operator_procedure": true,
 "fixture": {"path": "rust/x/tests/fixtures/procedure.md", "sha256": "<64 hex>"}}
```

A relative `path` is read under `card.repo`. New module `launch_inputs.rs` checks, in this order, and reads at most 4 MiB per file:

| Refusal | When |
| --- | --- |
| `required_input_invalid` | not an array, too many entries, an unknown field, a bad digest, a relative path without `card.repo` |
| `required_input_missing` | the file cannot be read or is not a regular file |
| `required_input_changed` | its SHA-256 differs |
| `required_fixture_missing` | `operator_procedure` without `fixture` (lane-admit), or the fixture is not a file of the pinned writer base with that content (writer host) |
| `required_fixture_not_sanitized` | the redactor would change the fixture (writer host) |

The message is `<code>: <path>`. It never quotes file content. The fixture is read from the blob of the base the writer checkout is made from, never from `card.repo` HEAD or a work tree: the two differ whenever the writer's base ref does. A run record or blob that cannot be read refuses.

## Call paths

- E1. `pg-spawnd lane-admit` and the spawn tools -> `lane_admit.rs::admit_with` -> new `launch_inputs::check(card)` before `check_writer_lanes`. The five codes join `lane_admit.rs::REASONS` and refuse as `RefusalKind::Lane(code)`. The admitted card keeps the field, so the run record shows it.
- E2. The run record gets the card's `required_inputs` before its first save (`native_writer_commands.rs::execute_request`, `native_batch_steps.rs`). `native_writer_host.rs::Host::prepare_at`, which the writer and the batch steps both use, reads it from the record after it pinned the base and before the checkout, and calls `launch_inputs::check_fixtures(repo, base, list)`; a refusal ends the run before the model starts. That file is near its line cap: add at most five lines.

## Reuse

`request_repo`, `parameter`, the `sha2` dependency, `redact`, `host_command` for the Git read and `admit_fixture` in tests.

## Tests

X1 and X3 are in `rust/pg-spawnd/src/lane_admit_tests.rs`, X2 in `rust/pg-spawnd/src/native_writer_base_tests.rs`, each on a temporary Git repository; X4 to X6 extend the harnesses of `native_writer_host_request_fixture.rs`, `tests/batch_steps_cli.rs` and `native_batch_steps_actions.rs`.

- X1. E1, changed. cargo target pg-spawnd::lane_admit::tests::a_missing_or_changed_required_input_refuses_the_launch. Asserts B1's refusal: an absent file and a file with other content refuse with their codes and the path, so does an operator procedure without a `fixture`, and no run state is written. Fails on the base.
- X2. E2, changed. cargo target pg-spawnd::native_writer_host::base_tests::a_fixture_is_judged_on_the_pinned_base. Asserts B2's refusal, with `HEAD` and `base_ref` on different commits: a fixture present at `HEAD` but absent or different at the base, and one at the base holding a secret-shaped value, refuse with no checkout made and the value not in the message; a clean fixture that only the base holds passes. Fails on the base.
- X3. E1, changed. cargo target pg-spawnd::lane_admit::tests::a_complete_input_list_is_admitted. Asserts B3's admission: the admitted card holds the list, and a card without the field is admitted as before. Fails on the base only for the invalid-entry case it also drives (an unknown field refuses).
- X4. E2, changed. cargo target pg-spawnd::native_writer_host::request_fixture::a_bad_fixture_in_the_launch_card_stops_the_writer. Asserts B4's writer path: a whole request whose card holds `required_inputs` and whose record does not, run through `execute` with git on its tool path, saves the list in the record and ends with exit 5 and `required_fixture_missing`, with no worktree and no `native.log`. Fails on the base.
- X5. E2, changed. cargo target batch_steps_cli::native_batch_steps_records_the_required_inputs_of_its_card. Asserts B4's batch record: the real `batch-steps` entry with that card leaves the list in `record.json` before the claim step runs. Fails on the base.
- X6. E2, changed. cargo target pg-spawnd::native_writer_host::batch_steps_actions::tests::a_bad_fixture_stops_the_batch_worktree. Asserts B4's batch refusal: with such a record, `worktree_with_disk` returns `required_fixture_missing` and makes no checkout. Fails on the base.

## Non-goals

No copying of inputs between hosts, no change of placement, of the writer brief or of review admission.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A launch with an absent or changed input does not start. | X1 |
| B2 | E2 | An operator procedure without a clean fixture in the writer's own base does not start. | X2 |
| B3 | E1 | A complete list is admitted; a malformed one refuses. | X3 |
| B4 | E2 | Both launch paths carry the list from the card to the refusal before the model starts. | X4 X5 X6 |

`docs/placement-rules.md` gets the card field and the five codes, and `docs/native-codex-writer.md` one sentence on the refusal at writer start. The card's `check_cmd` passes.
