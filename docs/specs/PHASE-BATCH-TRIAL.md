# PHASE-BATCH-TRIAL

plan_source: supplied keeper digest for plangraph:PHASE-BATCH-TRIAL and D-7266 and rule 3.1
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 268176eadfb5ca3deefb23e0d75bc49274253b9b5ba850993931d409baeded44
tree SHA-256: 891bf623d60edde4f8143c1471310c9374a3da737613c8c8f37f1263ea04dab2
evidence_after_deploy: Record trial checkpoint heads, reviewed deltas, queue and landing receipts, quota and wall-clock measures, and the corresponding baseline.

## Objective

Measure whether sustained file-cluster writers and integrated checkpoint PRs reduce delivery overhead on the current merge-queue path.

## Decision sources

D-2534 defines rule 3.1. D-5824, D-5835 and D-5840 authorize a trial with a long-lived Codex writer per file cluster and Claude orchestration, subject to the current routing registry. D-5837 keeps folded keys as evidence. D-7266 and `AGENTS.md::Branches and landing` replace the former GO and merge-part handoff with the protected-main queue. `skills/phase-batch-orchestration/SKILL.md::Packages and branches` supplies clustering and checkpoint sizing. Use the existing sizing checker and current authorized limit from the checkpoint ledger. Treat the digest's quota burn and gate delay as motivating observations unless a comparable historical sample is available.

## State and ownership

The trial orchestrator owns one cluster-to-writer assignment, source base, item list, candidate head and evidence record per checkpoint. Retain the same writer across the cluster's tasks and fix rounds. Group connected components of intersecting write sets. Keep each write path under one active owner. Split checkpoints at dependency-complete boundaries and record each folded item's proof with the umbrella. Keep blocked claims and release outcomes in the existing Keeper and run records. Stop on missing review or CI evidence and use the existing queue recovery without folding red heads into a different checkpoint.

## Call paths

Select authorized ready items with complete cards. Use existing batch writer briefs and one checkpoint candidate PR against `main` per approved group. Record exact writer head, fix deltas and integrated head. The attended session admits only reviewed candidates with the required checks. After queue merge, record the landed head and item evidence through the ordinary closure flow. Use a matched sample of ordinary small-item delivery for comparison and document the selection and missing measurements.

## Reuse

Use `rust/pg-hook/src/checkpoint_size.rs`, `docs/checkpoints/checkpoint-size.md`, the batch writer workflow, fork-free file clustering and current protected merge queue. Keep the trial ledger in the existing evidence destination.

## Tests

The Rust suite proves the checker accepts and refuses checkpoints at its byte and changed-file limits. The trial's previously missing acceptance evidence is a reproducible end-to-end record with a comparable baseline. Per checkpoint capture item and path count, distinct writer sessions, review heads and elapsed review time, workflow attempts, queue and landing durations, active versus elapsed writer time, and provider usage where available. Measure merged items per CI attempt and cold-start time per merged item. Report incomplete or unmatched samples explicitly.

## Non-goals

Production threshold changes, quota policy changes, shared integration branches or a new orchestration engine.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-hook --test checkpoint_size`. Run the released `checkpoint-size BASE HEAD` on each exact candidate. Submit the ledger with at least one executed checkpoint, merged and failed attempt outcomes, normalized metrics and a recommendation tied to those observations. A deferred review or missing queue record leaves that checkpoint unresolved.
