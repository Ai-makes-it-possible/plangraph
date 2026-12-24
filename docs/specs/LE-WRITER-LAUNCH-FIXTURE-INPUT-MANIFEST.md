# LE-WRITER-LAUNCH-FIXTURE-INPUT-MANIFEST

- plan_source. keeper item plangraph:LE-WRITER-LAUNCH-FIXTURE-INPUT-MANIFEST (coordinator lesson C56, 2026-12-03). Source digest SHA-256 24cd46f95c2d663c18ac9a46de40f25bcb8e84e4bb5e23ce862b5d32832274da (of the item block in the writer brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 9d17261ada7a90fc267d0154bbebfc4c564c6b573e6b6fdb4023d426ae64ea96
- tree SHA-256. 2dc9d5bd2b3fd4269755a393dd12a5a9cf385924e201e69beb222861a96498f8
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
| `required_fixture_missing` | `operator_procedure` without `fixture`, or the fixture is not a tracked file of `card.repo` HEAD with that content |
| `required_fixture_not_sanitized` | the redactor would change the fixture |

The message is `<code>: <path>`. It never quotes file content. The fixture is read from the HEAD blob, not from the work tree.

## Call paths

- E1. `pg-spawnd lane-admit` and the spawn tools -> `lane_admit.rs::admit_with` -> new `launch_inputs::check(card)` before `check_writer_lanes`. The five codes join `lane_admit.rs::REASONS` and refuse as `RefusalKind::Lane(code)`. The admitted card keeps the field, so the run record shows it.

## Reuse

`request_repo`, `parameter`, the `sha2` dependency, `redact`, `host_command` for the Git read and `admit_fixture` in tests.

## Tests

All in `rust/pg-spawnd/src/lane_admit_tests.rs`, on a temporary Git repository.

- X1. E1, changed. cargo target pg-spawnd::lane_admit::tests::a_missing_or_changed_required_input_refuses_the_launch. Asserts B1's refusal: an absent file and a file with other content refuse with their codes and the path, and no run state is written. Fails on the base.
- X2. E1, changed. cargo target pg-spawnd::lane_admit::tests::an_operator_procedure_needs_a_tracked_sanitized_fixture. Asserts B2's refusal: no fixture, an untracked fixture and a fixture holding a secret-shaped value refuse; the value is not in the message. Fails on the base.
- X3. E1, changed. cargo target pg-spawnd::lane_admit::tests::a_complete_input_list_is_admitted. Asserts B3's admission: the admitted card holds the list, and a card without the field is admitted as before. Fails on the base only for the invalid-entry case it also drives (an unknown field refuses).

## Non-goals

No copying of inputs between hosts, no change of placement, of the writer brief or of review admission.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A launch with an absent or changed input does not start. | X1 |
| B2 | E1 | An operator procedure without a clean tracked fixture does not start. | X2 |
| B3 | E1 | A complete list is admitted; a malformed one refuses. | X3 |

`docs/placement-rules.md` gets the card field and the five codes. The card's `check_cmd` passes.
