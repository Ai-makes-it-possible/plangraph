# SESSION-CLOSE-FINDINGS-CONTRACT

- plan_source — Supplied keeper item `plangraph:SESSION-CLOSE-FINDINGS-CONTRACT`, batch sb13-1102, 2026-12-21 12.33 UTC.
- base commit — `38e38aaee`.
- card SHA-256 — `1470b55391a2adc18041877637bb71f005141dbcf91d2c5db4a3ae05a60adaa2`.
- tree SHA-256 — `66c41eaf2403a496680ec2d1e49a14756d02920a29dbd0ce80c8c68f5831321a`.
- evidence_after_deploy — Deploy the updated binary with later resume support, or record no early activation.

## Objective

Publish numbered exact-head findings atomically and keep sessions with pending eligible work alive.

## Decision sources

D-6826 slice 2. rust/pg-session-resume/src/contract.rs::parse_status makes the latest HEAD authoritative, including a malformed line clearing an earlier value. rust/pg-session-resume/src/engine.rs::reap_idle currently has no findings check. Add that check to the stop slice contract in docs/SESSION-LIFECYCLE.md.

## State and ownership

One durable producer allocates round numbers under a per-lane flock. Publish the full reviewed head sidecar by private atomic rename before the complete prompt file. A crash after the first rename leaves a sidecar without a deliverable prompt. Reserve past orphan sidecars and keep old pairs immutable. Prompt content is opaque bytes. A pending round is above the recorded round and bound to the same current lane head and stop head when a stop snapshot exists.

## Call paths

E1. Add deliver to rust/pg-session-resume/src/main.rs::run. Validate lane name, numbered path, full reviewed head and readable nonempty prompt before publication. E2. Check pending rounds in reap_idle and recheck before signaling. Missing, malformed or mismatched evidence cannot grant delivery. Keep and report uncertainty once when the reaper cannot establish that a visible pending prompt belongs to a safe state. Keep the eligibility implementation in the new deliver/contract modules and make the near-limit engine file call it at the existing stop decision, including the final recheck.

## Reuse

Use rust/pg-session-resume/src/record.rs::write_private, rust/pg-session-resume/src/lock.rs::Lock and rust/pg-session-resume/src/contract.rs::parse_status. Make the pairing reader accessible to the future resume module in the same crate. Keep lock ordering explicit so ticks and producers cannot deadlock.

## Tests

- **X1 · E1 · B1 · new** — `rust/pg-session-resume/tests/deliver.rs` / `deliver_numbers_rounds_and_writes_the_sidecar`. Drive deliver twice and verify exact bytes, head and stable numbering including an orphan sidecar.
- **X2 · E1 · B1 · new** — `rust/pg-session-resume/tests/deliver.rs` / `concurrent_producers_never_share_a_round`. Run independent producers for one lane and assert unique complete pairs plus safe input refusal.
- **X3 · E2 · B2 · new** — `rust/pg-session-resume/tests/findings_reap.rs` / `pending_round_keeps_session_from_reaping`. Exercise a matching pending round, old and wrong-head rounds, and malformed latest HEAD via reap_idle.
- **X4 · E1 · B1 · new** — `rust/pg-session-resume/tests/deliver.rs` / `deliver_refuses_bad_input`. Invoke deliver with malformed lane and head, inaccessible prompt and an interrupted pair. The producer returns a reason and publishes no prompt.
- **X5 · E2 · B2 · new** — `rust/pg-session-resume/tests/contract.rs` / `malformed_latest_head_authorizes_nothing`. Evaluate the pending-pair contract with a valid status HEAD followed by a malformed one and assert a named refusal.

## Non-goals

Leave launch, resume and receipt ownership to subsequent slices.

## Acceptance

B1. Concurrent and interrupted publication makes no prompt visible without its sidecar. B2. Pending matching work protects the session and malformed evidence cannot authorize a round.

Run `cargo test --offline --locked --manifest-path rust/Cargo.toml -p pg-session-resume`.

## Open questions

- Q1. Which filename and input spelling should be frozen for deliver? A (default) Lane-qualified numbered prompt and head files under the existing lane status directory with a findings path input. B A lane-private directory and stdin input. Publish the chosen exact names, zero-padding and CLI flags before dispatching consuming slices.

Resolve the docs-map placeholder through the repository fragment naming rule before dispatch. New source and test mappings must point to the documentation in the write set.
