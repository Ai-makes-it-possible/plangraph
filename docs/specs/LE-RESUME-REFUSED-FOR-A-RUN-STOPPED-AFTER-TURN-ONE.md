# LE-RESUME-REFUSED-FOR-A-RUN-STOPPED-AFTER-TURN-ONE

- plan_source. Keeper item `plangraph:LE-RESUME-REFUSED-FOR-A-RUN-STOPPED-AFTER-TURN-ONE` (batch p9sg digest). D-7216 and D-7250 govern the Python bridge. FIX-ROUND-RESUME-THROUGH-SPAWNER describes the existing strict review-fix continuation.
- base commit. e75569ca387213a86155c6c1a8727b4f225d4b9a
- card SHA-256. 7e08795e57e3acbaf75caa8fe1951736e2161aff688f4f3bc78e0059395ce3e0
- tree SHA-256. 7b09cc82f0962d0ae787f1968825e41eb9287210bb8c46aa3899a0d075dc7ac7
- evidence_after_deploy. Resume an authorized first-turn disk-stop canary. Capture the old and new run IDs, actual initial checkout SHA, session continuity or fresh-session reason, and one representative missing-field refusal.

## Objective

Resume a safely ended native writer on its recorded host from the recorded head, with its prior session when available.

## Decision sources

`remote_ps.py::resume_run` requires host/session/worktree and head together, and `native_writer_commands.rs::reopen` normally requires that the original worktree and session remain present. Coordinate the shared CLI and owner wire changes with LE-DUPLICATE-WRITERS-FOR-ONE-BATCH. Preserve the strict path for existing explicit review-fix requests (a recorded change request with reviewed head) and recheck callers. Recovery of an otherwise safely ended native writer uses recorded host, verified native request/card, repository identity, and the recorded full final head. Accept any typed terminal stop reason. If no final head exists, prefer the pinned admitted base commit. A present but unavailable head is an explicit refusal. Never fall back to the current branch tip or run on a different host. Session and checkout are optional for recovery. Refuse a live generation or nonempty survivors until the existing supervisor confirms termination.

## State and ownership

At native terminal settlement, preserve a readable local head even when the normal review path never ran, using the owned worktree and its admitted repository. On early records with no head use the pinned base. On recovery, preserve the old record and assign a child run ID. A supervisor-guarded pointer on the original record binds the request digest, source SHA and child ID before launching. Same request during an in-progress recovery reads back that child. A different concurrent recovery refuses with its active child. Preserve original card and item allocation, transferring only the ended generation's execution reservation. Reconstruct the checkout with the existing native checkout path when it is absent or mismatched. Use the saved provider session if the owning host can resume it in the admitted checkout context. If its record is absent or the provider positively identifies it as unavailable, start a new session with the source card and recovered checkout. A transport uncertainty or authorization failure does not trigger fallback.

## Call paths

- E1. Rust `pg-spawnd resume RUN_ID [--prompt-file PATH]` resolves a typed request for local or recorded-host forwarding. Use a fixed default telling the writer to continue the admitted card from the recovered checkout and report progress. Validate optional prompt bytes through the existing prompt limit. Return one structured acknowledgement or a single-line refusal naming the specific missing or invalid field. Migrate the Python CLI branch in `cli.py` to one direct invocation of Rust, carrying existing options. Delete the now-unused Python `remote_ps.py::resume_run` and its projection logic. Move existing resume adapter calls in the CLI and remote projection to the same Rust wire. Port test_remote_resume_ack_clears_previous_outcome from tests/test_spawner_remote_ps.py before removing the superseded Python test.
- E2. Extend `native_writer_remote_resume.rs::Request` and owning-host `resume-local` to distinguish strict resume/recheck from terminal recovery. Keep backwards decoding of existing strict wire inputs. Perform the record match, owner guard and pinned checkout on the destination. After a positive acknowledgement, emit the new running child receipt with immutable parent linkage. A lost refresh must never re-label the prior run as running.

## Reuse

Use `native_writer_scope.rs::read_verified_request`, the supervisor guard, the existing remote acknowledgement binding and native writer checkout and session APIs. Keep existing provider session and review-head verification for strict fix rounds. Share the Rust recovery decision between CLI and remote entry.

## Tests

- `ended_writer_recovers_disk_stop_with_original_head_and_optional_session` drives native CLI and remote acknowledgement. Cover stopped runs with and without provider session, with a missing old worktree, and with no head but an admitted base. Assert parent preservation, new identity, pinned checkout, default prompt and actual provider command.
- `ended_writer_recovery_refuses_bad_pins_and_reconciles_lost_ack` covers missing host, missing card, unavailable declared head, live process, and same/different concurrent retry. Assert one launch and a single specific refusal line when applicable.
- Preserve the strict fix-round tests for wrong cwd/head, request replay and same native session.

## Non-goals

Recovery of foreign run kinds, unverified repository adoption and reopening a run with an active supervisor are outside this item.

## Acceptance

Run from the checkout root.

```sh
cargo test --manifest-path rust/Cargo.toml --locked -p pg-spawnd --test native_resume_route
```
