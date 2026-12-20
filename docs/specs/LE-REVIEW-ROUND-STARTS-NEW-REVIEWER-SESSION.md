# LE-REVIEW-ROUND-STARTS-NEW-REVIEWER-SESSION

- plan_source. Keeper item `plangraph:LE-REVIEW-ROUND-STARTS-NEW-REVIEWER-SESSION` (batch p9sg digest). D-6528, D-6580, D-7009 and D-7267. Rules 3.65 and 3.67 require session reuse and D-7267 requires delta review.
- base commit. e75569ca387213a86155c6c1a8727b4f225d4b9a
- card SHA-256. 190f060b733cbc272d03e3eb052c46ef73416c0287cd4e2931536c7937da1d06
- tree SHA-256. e722e1fd6287aac6e911c6f6142e14d7002fe750828628f012a31f2f7ce8a080
- evidence_after_deploy. Read back two rounds from a supported harness with the same reviewer session and host, a writer reply in round two, the exact reviewed head and reported cached and uncached input counts.

## Objective

Resume the same eligible reviewer session for each delta round and preserve direct writer replies and cache usage in the round record.

## Decision sources

- Use authoritative prior seat records, never a transcript path supplied by the writer as identity. Bind prior reviewer run, seat scope and family, harness, serving model, host, repository, reviewed head and `review_session_id`. This nullable string lives on the owning seat's attempt and terminal run row, and comes only from structured stdout emitted by the actual admitted harness. Add `run/review_session.rs::session_id_from_event`: Codex uses `type=thread.started` and `thread_id` (as consumed by `native_writer_session.rs::execute_with_disk_guard`), Claude uses `type=system, subtype=init` and `session_id` (see the JSON init envelope in `served_telemetry.py`), and AGY uses `event=init` and `conversation_id` (see `worker-core/tests/fixtures/agy/agy-text-run.jsonl`). Other harnesses and invalid or inconsistent IDs emit null plus a typed reason. On resume, the emitted ID must equal the saved ID before the verdict can be bound. `review_dispatch.rs::load_authoritative_record` already reads persisted seat records and `review_part_scope.rs::PartDispatch::record` binds the part scope. D-7267 limits work to the prior reviewed head through the current pinned candidate, then the existing policy checks coverage and reuse. Same-family rules and strict-part delta requirements continue to apply.
- The next seat inherits the prior admitted harness and host when the leg supports provider continuation and the record supplies the necessary session. The provider adapter chooses the established resume command, such as Codex exec resume, AGY conversation, or Claude resume. A leg with no continuation support or a verified missing provider session returns the precise limitation in the review report. If policy needs an eligible replacement, start it only via existing routing and label it as a fresh seat with fresh coverage. Unknown transport or mismatched scope yields a refusal. Never resume a session belonging to a different reviewer, part, or repository.

## State and ownership

The review run record owns the previous review link, current round, reviewer session binding, harness, host and reviewed head. Retain parent evidence. The new round has its own run ID and verdict. Use the seat admission guard to serialize continuation of one prior seat at a time and reconcile retries by the prior run, new head, part and round. Retain immutable outbox text and attachment hashes for writer answers so retries cannot change a seat's input while keeping its run identity. Keep cached and uncached input token counts as separate nullable nonnegative values. Parse provider counters through the existing usage path and derive uncached from total minus cached only when both operands are valid. No supported counter means null.

## Call paths

- E1. Extend `plangraph review` with repeatable `--previous-review RUN_ID` and an optional bounded writer-answer file scoped to the same head delta. Resolve those records at `review_dispatch.rs::spawn_one_seat`; infer the delta base from their existing reviewed head and fail on inconsistent explicit `--previous-head`. Pass the delta and writer answers directly in the spawner request. Update `skills/batch-writer/SKILL.md` and `skills/batch-writer/references/procedures.md` to map REVIEW_PREV to the prior review's recorded run ID and pass that ID as `--previous-review`. This replaces the top-level round dispatch of the historical `handoffs/plan-order/bin/review.sh` named by the incident. Switch its remaining site callers to `plangraph review` in the rollout. The handoff script is outside the checked-out repository, so this card changes the maintained procedure and Rust implementation.
- E2. Carry continuation through regular selected review and part review dispatch, including the native writer's selected-seat path. Extend `review_part_launch.rs::start` and the shared `LaunchAdapter::request_for_launch` path to construct the continuation using the bound leg. Prepare/revalidate the new head through existing isolation before invoking the provider. `runs.rs::start_prepared` identifies the admitted harness in the attempt metadata. In `run/monitor.rs`, enable the decoder for review stdout only, and in `run/capture.rs` decode complete structured event lines before discarding the bounded stream prefix. Hold only the checked session ID and reason, then save them with the attempt before terminal verdict processing. `attempt_outcome.rs` projects that same ID and the cache counters. Prompt text, stderr and tail fragments supply no identity. Preserve the existing verdict parser and per-part evidence binding.

## Reuse

Use the existing review delta preparation, part checkout, provider argv generation and process lifecycle. Reuse the published review artifacts for attachment and verdict identity, and the attempt outcome parsing in `attempt_outcome.rs` for usage.

## Tests

- `review_continuation_reuses_own_session_on_bound_host_with_delta_and_reply` drives the review CLI twice, using fixture provider processes and a temporary Git repository. Assert the next invocation is a provider continuation of the recorded reviewer session and receives exactly the delta and writer replies. Assert the new verdict is bound to the new head and the record contains exact round counters and the original session ID is captured despite output larger than the retained tail. Use all three harness fixtures and include a conflicting-ID refusal.
- `review_continuation_refuses_cross_scope_and_reports_provider_limitations` drives selected/MCP and part runners. Test mismatched head, foreign reviewer, no configured resume, unavailable session, unavailable host, and a simultaneous retry. Verify one accepted resume and explicit fresh-seat telemetry for a policy-approved replacement.

## Non-goals

Changing vote tiers, reopening writer sessions, introducing a reviewer model fallback, and authorizing broad re-review are outside this item.

## Acceptance

Run from the checkout root.

```sh
cargo test --manifest-path rust/Cargo.toml --locked -p pg-spawnd --test review_continuation && cargo test --manifest-path rust/Cargo.toml --locked -p plangraph-cli --test review_continuation
```
