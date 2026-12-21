# LE-ROW-GATE-NO-PUSH-CUTOFF-STRANDS-FROZEN-TRAIN

- plan_source: Supplied Keeper digest for `plangraph:LE-ROW-GATE-NO-PUSH-CUTOFF-STRANDS-FROZEN-TRAIN`; rules 3.39 and 3.63, D-6514, D-6520, D-6585, D-7133, D-7149 and D-7267.
- base commit: `e75569ca387213a86155c6c1a8727b4f225d4b9a`
- card SHA-256: 4e0ebc9bf1098bc4ba3686972ee2c6ab23aeb5023db18e57356b72b5bb214118
- tree SHA-256: 891bf623d60edde4f8143c1471310c9374a3da737613c8c8f37f1263ea04dab2
- evidence_after_deploy: Capture a merge-group candidate and a later-ready independent PR. Record the candidate SHA and its required check result through landing, and the later PR's separate queue entry.

## Objective

Preserve the readiness cutoff for a frozen historical train and verify that current queue candidates are independent of later-ready PRs.

## Decision sources

D-6514 and historical rule 3.63 freeze train selection at push. D-6520 raised the finding and D-6585 made the parent depend on `LRG-S1-PUSH-CUTOFF`. Rule 3.124(5), D-7133 and D-7149 (decision log line 94), retired the router's `merge-part` and `go-row-gate`. D-7267 (decision log line 7033) moved admission to the GitHub merge queue. Verify the remaining invariant on each active owner before closing the parent.

## State and ownership

GitHub owns the merge-group candidate, keyed by its head and base. The legacy Rust plan reads `pushed_at` and per-head `ready_at` from its supplied evidence. Neither check writes readiness or rebuilds a candidate.

## Call paths

`rust/plangraph-cli/src/batch_merge.rs` compares eligibility to `pushed_at`, checks part membership and verifies ancestry for folded heads. A ready head observed after the cutoff belongs to the next selection. `.github/workflows/tests.yml:8` and `:135` run required CI on the merge-group candidate, with `:1754` checking its CI tier. Confirm the queue path has no live all-ready PR query feeding its acceptance decision.

## Reuse

Keep the Rust batch planner and its fixtures as historical compatibility coverage. The queue-generated candidate and its required checks are the production evidence.

## Tests

Run the existing `two_ready_prs_refuse_single_and_accept_frozen_batch` integration target and the other rows in `tests/batch_merge.rs`. Compare the recorded scope of the fixture to the original finding, including a later-ready head and a pre-cutoff omitted head. The base already contains the Rust cutoff and the queue path. Collect the live queue witness in the header before closing `LRG-S1-PUSH-CUTOFF` or this parent. The verification card has an empty write set.

## Non-goals

Historical decision parsing stays with the existing close/backfill path. GitHub owns candidate creation and queue membership.

## Acceptance

The Rust target passes and the queue witness binds the existing candidate unchanged through its required checks. A pre-cutoff missing part stays a refusal in the legacy Rust planner. Record the disposition of the dependency alongside the evidence.
