# ALPHA-GATHERS-EVERY-WRITER-HEAD-BY-CODE

- plan_source. Supplied keeper digest for `plangraph:ALPHA-GATHERS-EVERY-WRITER-HEAD-BY-CODE`.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `a7d990db2365d56410d3c103b0e10d2b04387105ec0193b51c388c1c0b195912`.
- tree SHA-256. `6a91bb7e794e585b02dd133ec85de24ce10da499645605148d9f8d4c9aabe578`.
- evidence_after_deploy. Record two independent batch branches where one is held for a red check and the other reaches the queue, with one deduplicated finding for a stranded head and retained coverage of historical alpha.

## Objective

Preserve every writer head and detect stalled deliveries or idle places while landing independent batches through the main merge queue.

## Decision sources

D-7267 explicitly retires alpha and beta as intake branches. D-7266 binds their existing work to the tranche ledger and PR #1449. `AGENTS.md:45` and the operating model's Integration and landing section bind new work to green main and one PR per batch. The older instruction to start from and collect every writer onto alpha is superseded. At the pinned base `rust/pg-spawnd/src/native_writer_commands.rs::writer_base` still defaults to alpha-good and `rust/pg-spawnd/src/native_writer.rs` still calls `collect_alpha` for terminal heads. `rust/plangraph-cli/src/oversight/checks/alpha.rs` already watches stranded heads and idle places. Its capacity timing is retained.

## State and ownership

For a new batch, the coordinator owns an immutable green main baseline and unique batch branch. The writer pins each valid committed head beyond that baseline into the existing review-visible object database before deleting a disposable checkout, then attempts delivery through the existing branch and receipt path when the head is accepted. Persist head, base, destination branch, delivery outcome and timestamp with the run. Failed or unreviewed content remains pinned for its owning writer and review until it meets the branch delivery policy. A retry verifies pinned identity and current branch head, and reuses the existing published receipt if it already matches. Keep historical alpha outbox and dispositions for tranche settlement. Do not add new entries to the alpha intake outbox.

## Call paths

Fresh feeder and direct native writers default to pinned main. A fix or dependency-stacked writer uses its explicitly bound branch/base and existing justification. Record the exact comparison base. Reject alpha and beta as destinations for new work. Replace the terminal `Driver::collect_alpha` callback with exact-head preservation and existing branch delivery. Update its fake implementation in `native_writer_test_driver.rs`, its delegation in `native_writer_crash_fixture.rs`, and the direct fixture assertions in `native_writer_tests.rs` and `native_writer_quota_tests.rs`.

In `oversight/checks/alpha.rs::evaluate`, resolve the repository slug from its configured checkout and use one bounded, paginated `Gh::pages("pulls?state=open&per_page=100", None)` lookup per repository per pass, following `oversight/checks/ready.rs::observe_in_repository`. Require same head repository, exact destination branch, exact writer head and PR base `main`. Use a verified landing receipt for a merged head and the recorded run disposition for an active hold. A complete lookup without a match permits a stranded-head finding after the existing 15-minute threshold. For unavailable or malformed forge data set `Observation.complete=false` with an explicit `blind` reason, retain previous forge-dependent findings and keep evaluating independently observable holds and idle places. An absent PR must never be inferred from a failed lookup. Deduplicate by run and head. Existing tranche heads use their ledger disposition and reference PR.

## Reuse

Use `native_writer_host.rs::publish_head`, `native_writer_push.rs`, `native_writer_merge.rs`'s exact head copy, `oversight/checks/writer_balance.rs` and the already owned queue. Keep explicit legacy read paths for closing tranches.

## Tests

`fresh_writer_defaults_to_main_and_never_calls_alpha_intake` drives the ordinary writer start and completion. `red_sibling_does_not_block_batch_branch_delivery` drives two disjoint branch deliveries with a red first result. Verify preserved exact heads and unchanged alpha/beta refs. `stranded_head_and_idle_places_emit_one_finding_each` exercises repeated passes, complete missing and restored PR evidence, a same-branch PR at a different head, and fresh capacity timing. A forge failure or malformed page must leave the prior finding state unresolved while idle detection continues. Exercise respawn after a lost push response.

## Non-goals

Reopening shared intake branches, force-pushing, queueing a red branch, re-reviewing unchanged blobs or altering the tranche ledger.

## Acceptance

Run the card checks and confirm the named tests executed. Verify the next independent batch pair with no alpha or beta writes and a traceable disposition per exact writer head.
