# LE-RESUME-REFUSED-FOR-A-RUN-STOPPED-AFTER-TURN-ONE

- plan_source. Keeper item `plangraph:LE-RESUME-REFUSED-FOR-A-RUN-STOPPED-AFTER-TURN-ONE` (batch p9sg digest). D-7216 and D-7250 govern the Python bridge. FIX-ROUND-RESUME-THROUGH-SPAWNER describes the existing strict review-fix continuation.
- base commit. e75569ca387213a86155c6c1a8727b4f225d4b9a
- card SHA-256. 5084f3121c77e6b1a5277b72fe85d019a0e9a3026c07d3a41fe157731babdc0f
- tree SHA-256. a33c342ff3dbdbeb472fafac1838fee2cb04086430682be8f9dc1eda8ebf6262
- evidence_after_deploy. Resume an authorized first-turn disk-stop canary. Capture the old and new run IDs, actual initial checkout SHA, session continuity or fresh-session reason, and one representative missing-field refusal.

## Objective

Resume a safely ended native writer on its recorded host from the recorded head, with its prior session when available.

## Decision sources

`remote_ps.py::resume_run` requires host/session/worktree and head together, and `native_writer_commands.rs::reopen` normally requires that the original worktree and session remain present. Implementation prerequisite edge. LE-DUPLICATE-WRITERS-FOR-ONE-BATCH, pinned to PR 1522 head `185eabd55fe7`, defines dispatcher owner, generation and native CLI/owner wire. Require its implementation before dispatch, or pin its earlier implementing commit in the same dependency-closed batch. Use its owner generation and owning-host routing for recovery. Preserve the strict path for existing explicit review-fix requests (a recorded change request with reviewed head) and recheck callers. Recovery of an otherwise safely ended native writer uses recorded host, verified native request/card, repository identity, and the recorded full final head. Accept any typed terminal stop reason. If no final head exists, prefer the pinned admitted base commit. A present but unavailable head is an explicit refusal. Never fall back to the current branch tip or run on a different host. Session and checkout are optional for recovery. Refuse a live generation or nonempty survivors until the existing supervisor confirms termination.

## State and ownership

At native terminal settlement, preserve a readable local head even when the normal review path never ran, using the owned worktree and its admitted repository. On early records with no head use the pinned base. On recovery, preserve the old record and assign a child run ID. Under the original supervisor guard, record `recovery_link` as `{version: 1, child_run_id, request_sha256, source_sha, owner_generation}` before launching. The child stores `recovered_from` as `{version: 1, parent_run_id, source_sha, owner_generation}`. Use the transferred generation to bind both links. Validate both records, exact source and admitted host before resolving a link. Never replace parent status, exit code, end time or final head. Same request during an in-progress recovery reads back that child. A different concurrent recovery refuses with its active child. Preserve original card and item allocation, transferring only the ended generation's execution reservation. Reconstruct the checkout with the existing native checkout path when it is absent or mismatched. Use the saved provider session if the owning host can resume it in the admitted checkout context. If its record is absent or the provider positively identifies it as unavailable, start a new session with the source card and recovered checkout. A transport uncertainty or authorization failure does not trigger fallback.

## Call paths

- E1. Rust `pg-spawnd resume RUN_ID [--prompt-file PATH]` resolves a typed request for local or recorded-host forwarding. Use a fixed default telling the writer to continue the admitted card from the recovered checkout and report progress. Validate optional prompt bytes through the existing prompt limit. Return one structured acknowledgement or a single-line refusal naming the specific missing or invalid field. Add `pg-spawnd recheck RUN_ID [--state PATH]` to `cli.rs`, forwarding the existing strict `recheck: true` request to the same saved generation with an empty prompt. It revalidates the original saved head and never creates a child. In Python `cli.py`, replace the resume/recheck branches with the sole early Rust dispatch line for those verb names, before argparse's mandatory prompt-file validation. It passes the raw argv, including a leading global `--state PATH` and existing `--add-item`/`--decision` flags, to `pg-spawnd` and returns its status. Delete the superseded argparse declarations and both branches from `cli.py`, plus `remote_ps.py::resume_run` and its now-unused projection code. Coordinate with the prerequisite's CLI dispatch and keep one Python compatibility invocation line.
- E2. Extend `native_writer_remote_resume.rs::Request` and owning-host `resume-local` to distinguish strict resume/recheck from terminal recovery. Keep backwards decoding of existing strict wire inputs. Perform the record match, owner guard and pinned checkout on the destination. After a positive acknowledgement, emit the new running child receipt with immutable parent linkage. A lost refresh must never re-label the prior run as running.
- E3. `records.rs::read_record` and `run_owner_client.rs::View::project` validate a linked child against the owner record and expose its ID as `active_recovery_run_id` when the child is confirmed active. Result for the parent retains its terminal fields. `records_ps.rs::list` emits the child as its own row, with one row per run ID, and includes the link on full parent listings. Active listings include the verified running child only. An unknown child projection leaves the parent terminal and reports recovery as unresolved. The raw fields remain available in old compatibility receipts.

## Reuse

Use `native_writer_scope.rs::read_verified_request`, the supervisor guard, the existing remote acknowledgement binding and native writer checkout and session APIs. Keep existing provider session and review-head verification for strict fix rounds. Share the Rust recovery decision between CLI and remote entry.

## Tests

- `ended_writer_recovers_disk_stop_with_original_head_and_optional_session` drives native CLI and remote acknowledgement. Cover stopped runs with and without provider session, with a missing old worktree, and with no head but an admitted base. Assert parent preservation, new identity, pinned checkout, default prompt and actual provider command.
- `ended_writer_recovery_refuses_bad_pins_and_reconciles_lost_ack` covers missing host, missing card, unavailable declared head, live process, and same/different concurrent retry. Assert one launch and a single specific refusal line when applicable.
- Port `tests/test_spawner_remote_ps.py::test_remote_resume_ack_clears_previous_outcome` to Rust `native_resume_route::recovery_ack_preserves_terminal_parent_and_projects_running_child` before deleting the obsolete Python test. Drop readback after ack, then assert the parent still has its exact terminal status, `ended`, `exit_code` and `final_head`. The child has a different ID, an exact backlink, `running` status and no inherited terminal fields. Verify result/ps and idempotent replay of the same child. Add a direct and compatibility-path recheck control that reuses the old run ID and never enters recovery.
- Preserve the strict fix-round tests for wrong cwd/head, request replay and same native session.

## Non-goals

Recovery of foreign run kinds, unverified repository adoption and reopening a run with an active supervisor are outside this item.

## Acceptance

Run from the checkout root.

```sh
cargo test --manifest-path rust/Cargo.toml --locked -p pg-spawnd --test native_resume_route
```
