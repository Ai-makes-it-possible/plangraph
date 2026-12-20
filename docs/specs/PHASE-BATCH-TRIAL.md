# PHASE-BATCH-TRIAL

plan_source: supplied keeper digest for plangraph:PHASE-BATCH-TRIAL and D-7266 and rule 3.1
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: cc110d8c4b63085998bf0d745b366395fff5150800c216a0a2fac4c870c30df6
tree SHA-256: 891bf623d60edde4f8143c1471310c9374a3da737613c8c8f37f1263ea04dab2
evidence_after_deploy: Record trial checkpoint heads, reviewed deltas, queue and landing receipts, quota and wall-clock measures, and the corresponding baseline.

## Objective

Measure whether sustained file-cluster writers and integrated checkpoint PRs reduce delivery overhead on the current merge-queue path.

## Decision sources

D-2534 defines rule 3.1. D-5824, D-5835 and D-5840 authorize a trial with a long-lived Codex writer per file cluster and Claude orchestration, subject to the current routing registry. D-5837 keeps folded keys as evidence. D-7266 and `AGENTS.md::Branches and landing` replace the former GO and merge-part handoff with the protected-main queue. `skills/phase-batch-orchestration/SKILL.md::Packages and branches` supplies clustering and checkpoint sizing. Use the existing sizing checker and current authorized limit from the checkpoint ledger. Treat the digest's quota burn and gate delay as motivating observations unless a comparable historical sample is available.

## State and ownership

The trial orchestrator owns one cluster-to-writer assignment, source base, item list, candidate head and evidence record per checkpoint. Retain the same writer across the cluster's tasks and fix rounds. Group connected components of intersecting write sets. Keep each write path under one active owner. Split checkpoints at dependency-complete boundaries and record each folded item's proof with the umbrella. Keep blocked claims and release outcomes in the existing Keeper and run records. Stop on missing review or CI evidence and use the existing queue recovery without folding red heads into a different checkpoint.

## Call paths

Select authorized ready items with complete cards. For each package, record `BASE = git merge-base TARGET HEAD`, where `TARGET` is the pinned protected-main tip at packaging time, or the exact predecessor checkpoint head if an authorized stack is used. Record both object IDs and the computed base. Run the released `checkpoint-size BASE HEAD` against the exact packaged head and the interim limits in `docs/checkpoints/checkpoint-size.md:3` unless a later recorded operator limit applies. If the target or packaged head changes, compute and record a new base and size for that candidate. Use existing batch briefs and protected queue review. Record fix deltas, queue attempt and landed head on the trial row. Select a matched sample of ordinary small-item delivery and document its selection and missing measurements.

## Reuse

Use `rust/pg-hook/src/checkpoint_size.rs`, the batch writer workflow and the current protected merge queue. Use the operator-configured checkout of the separate checkpoint evidence ledger named by `docs/checkpoints/checkpoint-size.md:73`. Require `PHASE_BATCH_LEDGER_ROOT` to select that checkout explicitly and write `phase-batch-trial/checkpoints.json` within it, relative to the ledger repo root. Review r1 muse: rejected, `docs/checkpoints/checkpoint-size.md:73` supplies no external repository slug. Open point for the implementer: obtain the authorized ledger checkout from the orchestrator before starting the trial.

## Tests

Run the Rust checkpoint-size suite. Require a version-1 JSON object with a `rows` array in the separate ledger. Each row represents one packaged checkpoint or matched baseline delivery and has `cohort` (`trial` or `baseline`), `pr`, `target_sha`, `base_sha`, `head_sha`, `files`, `diff_bytes`, `folded_keys`, `writer_run_ids`, `review_heads` (with verdict and review run IDs), `ci_attempts` (run ID, attempt and outcome), `queue_run`, `landed_sha`, `outcome` (`merged`, `failed` or `unresolved`), and `measurements` containing review, queue and elapsed times, cold-start time and provider usage. Missing measurements are null with a reason. A failed or deferred checkpoint retains its row and attempted receipts. Run the card's `jq -e` evidence gate. It fails for a missing ledger, an empty or baseline-only ledger, or a claimed trial merge lacking its review, queue or landing fields.

## Non-goals

Production threshold changes, quota policy changes, shared integration branches or a new orchestration engine.

## Acceptance

Run the card command to verify the checkpoint-size suite and a nonempty, assigned ledger containing at least one verified merged trial checkpoint and one matched merged baseline delivery. Open the recorded queue run and confirm the landed commit and folded keys. Include review convergence, merged items per CI attempt, cold-start time per item, elapsed time and observed provider usage in the trial findings. Record incomplete measurements and failed attempts on the ledger rows.
