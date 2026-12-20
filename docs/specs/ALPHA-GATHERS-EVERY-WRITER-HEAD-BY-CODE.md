# ALPHA-GATHERS-EVERY-WRITER-HEAD-BY-CODE

- plan_source. Supplied keeper digest for `plangraph:ALPHA-GATHERS-EVERY-WRITER-HEAD-BY-CODE`.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `0835cb936eb02f0f65eea2709ecc67ca779e743856fadade3b48adcbb1e5e522`.
- tree SHA-256. `990f98592a81a6582f4cb68161394f130b90d64ad78fe760a900c35086b08cf7`.
- evidence_after_deploy. Record two independent batch branches where one is held for a red check and the other reaches the queue, with one deduplicated finding for a stranded head and retained coverage of historical alpha.

## Objective

Preserve every writer head and detect stalled deliveries or idle places while landing independent batches through the main merge queue.

## Decision sources

D-7267 explicitly retires alpha and beta as intake branches. D-7266 binds their existing work to the tranche ledger and PR #1449. `AGENTS.md:45` and the operating model's Integration and landing section bind new work to green main and one PR per batch. The older instruction to start from and collect every writer onto alpha is superseded. At the pinned base `rust/pg-spawnd/src/native_writer_commands.rs::writer_base` still defaults to alpha-good and `rust/pg-spawnd/src/native_writer.rs` still calls `collect_alpha` for terminal heads. `rust/plangraph-cli/src/oversight/checks/alpha.rs` already watches stranded heads and idle places. Its capacity timing is retained.

## State and ownership

For a new batch, the coordinator owns an immutable green main baseline and unique batch branch. The writer pins each valid committed head beyond that baseline into the existing review-visible object database before deleting a disposable checkout, then attempts delivery through the existing branch and receipt path when the head is accepted. Persist head, base, destination branch, delivery outcome and timestamp with the run. Failed or unreviewed content remains pinned for its owning writer and review until it meets the branch delivery policy. A retry verifies pinned identity and current branch head, and reuses the existing published receipt if it already matches. Keep historical alpha outbox and dispositions for tranche settlement. Do not add new entries to the alpha intake outbox.

## Call paths

Fresh feeder and direct native writers default to pinned main. A fix or dependency-stacked writer uses its explicitly bound branch/base and existing justification. Record the exact comparison base. Reject alpha and beta as destinations for new work. Replace the terminal auto-collect call with preservation and branch delivery. In oversight, evaluate each delivered or held terminal head against its expected batch ref and a matching PR or recorded hold. Emit a finding if a head remains without an acknowledged disposition after the current intake age threshold. Deduplicate by run and head. Keep idle observations tied to the existing ready-work and fresh capacity inputs. Existing tranche heads are tracked against their ledger disposition and reference PR. One held branch does not hold another.

## Reuse

Use `native_writer_host.rs::publish_head`, `native_writer_push.rs`, `native_writer_merge.rs`'s exact head copy, `oversight/checks/writer_balance.rs` and the already owned queue. Keep explicit legacy read paths for closing tranches.

## Tests

`fresh_writer_defaults_to_main_and_never_calls_alpha_intake` drives the ordinary writer start and completion. `red_sibling_does_not_block_batch_branch_delivery` drives two disjoint branch deliveries with a red first result. Verify preserved exact heads and unchanged alpha/beta refs. `stranded_head_and_idle_places_emit_one_finding_each` exercises repeated passes, missing and restored PR evidence, existing historical disposition and fresh capacity timing. Exercise respawn after a lost push response.

## Non-goals

Reopening shared intake branches, force-pushing, queueing a red branch, re-reviewing unchanged blobs or altering the tranche ledger.

## Acceptance

Run the card checks and confirm the named tests executed. Verify the next independent batch pair with no alpha or beta writes and a traceable disposition per exact writer head.
