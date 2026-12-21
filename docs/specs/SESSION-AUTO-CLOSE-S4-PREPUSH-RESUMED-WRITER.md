# SESSION-AUTO-CLOSE-S4-PREPUSH-RESUMED-WRITER

- plan_source — Supplied keeper item `plangraph:SESSION-AUTO-CLOSE-S4-PREPUSH-RESUMED-WRITER`, batch sb13-1102, 2026-12-21 12.33 UTC.
- base commit — `38e38aaee`.
- card SHA-256 — `7fef4a6e902285bc5298348c27c427876c87f2b58fd24c8db7ac8142703ce5e4`.
- tree SHA-256 — `219b9ca7124a86e067163f8e70c7258c8748c3e7c2670761980ee8e4cc1ec600`.
- evidence_after_deploy — Required. Use an authorized lane fixture for the positive and negative push paths after gate release.

## Objective

Recognize a proved same-session fix round at the writer’s pre-push gate.

## Decision sources

D-6826 assigns the gate to the writer-flow owner and requires a routing D-id for edits. Main’s tools/hooks/pre-push:244 delegates open-PR checks to Rust. Its trailer validator checks writer identity shape only at tools/ci_commit_gate.py:527. A recorded resume does not establish separate push authority.

## State and ownership

Consume a completed resume receipt and its numbered findings pair from the lifecycle owner. Bind current writer identity, lane, reviewed parent, worktree and round, and use the receipt’s exact prompt comparison. The pushed fix commit can differ from the reviewed parent. A caller-provided handle or arbitrary findings path cannot grant access. Unknown, stale, unacknowledged or mismatched resume evidence gets no exception. Existing ordinary writer authority and all other push checks still apply.

## Call paths

E1. At the existing Rust pre-push entry rust/pg-hook/src/pre_push.rs::run_with_prior_ci, add the managed lane writer check before an offline or remote PR result can grant passage. The installed tools/hooks/pre-push:537 lane path already invokes that entry through the CLI. Published receipt refs and train admission stay on their existing path.

## Reuse

Reuse the settled receipt from SESSION-CLOSE-RESUME-ON-FINDINGS and the reviewed-head pair from SESSION-CLOSE-FINDINGS-CONTRACT. Read the same receipt schema and check the facts it proves through the lifecycle owner’s public reader if it lands in that crate. Keep the current Git ancestry and exact-head fast-check gates.

## Tests

- **X1 · E1 · B1 · changed** — `rust/pg-hook/tests/pre_push.rs` / `resumed_lane_writer_requires_a_matching_findings_receipt`. Drive the production gate with admitted ordinary and resumed writers and a rejected unknown writer. Include stale review head, wrong identity or worktree, modified prompt, and an offline GitHub check.

## Non-goals

Keep the existing Python hook and its gate dispatch intact. Keep reviewer identity, routing approvals and overrides outside this slice.

## Acceptance

B1. Check the real lane pre-push behavior and confirm a denied session receives no bypass. Gate owner signs off on exact paths and accepted evidence source before rollout.

Run `cargo test --offline --locked --manifest-path rust/Cargo.toml -p pg-hook --test pre_push`.

## Open questions

- Q1. What proves ordinary writer identity at this gate? A (default) The writer-flow owner names its trusted admission source and maps the existing checks before adding resumed-writer handling. B Land the parent writer-flow gate first and extend it once a runtime source exists. What receipt interface should the gate consume? A (default) The lifecycle owner’s versioned public receipt via an existing CLI boundary. B A shared reader as a separately scoped dependency edit.
