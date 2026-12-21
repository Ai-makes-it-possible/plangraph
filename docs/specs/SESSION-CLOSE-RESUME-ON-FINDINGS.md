# SESSION-CLOSE-RESUME-ON-FINDINGS

- plan_source — Supplied keeper item `plangraph:SESSION-CLOSE-RESUME-ON-FINDINGS`, batch sb13-1102, 2026-12-21 12.33 UTC.
- base commit — `38e38aaee`.
- card SHA-256 — `01bdfe910e9365bb03fb40861fa2d08be25f4fdd662b35b33021226a882295d8`.
- tree SHA-256 — `18a70c0c95f2609231cee8553d9bdd65610a29730bc356e90715c64753681424`.
- evidence_after_deploy — Required via S2. Exhibit a stop ID and later resume receipt at the same lane and handle.

## Objective

Resume the stopped writer on its reviewed-head findings and advance the round only on a claim-bound receipt.

## Decision sources

D-6826 slice 4. SESSION-CLOSE-FINDINGS-CONTRACT owns pairing and SESSION-CLOSE-LAUNCH-WRAPPER owns identity. docs/specs/FIX-ROUND-RESUME-THROUGH-SPAWNER.md requires host, session and worktree binding for native Codex, and docs/specs/LE-WRITER-RESPAWN-STARTS-FRESH-SESSION.md requires destination-saved identity. Fleet resume must retain those boundaries. The parent item mentions a host with free RAM, so a cross-host transfer needs a decision before changing the existing host boundary.

## State and ownership

The lifecycle tool moves stopped to claimed to launched to acked or failed. Persist claim ID, selected round, transcript offset and worktree before spawn under the tick lock. Reconcile the same claim after restart. Use the wrapper’s identity and reject stale or mismatched records. Count each definite failure once, retry up to three attempts, and record definitive refusal and preserve ambiguous claims for reconciliation. Only acknowledgement advances the consumed round, including acknowledgement after child exit. Publish running or stopped state to the matched lane marker with a discriminator usable by the feeder.

## Call paths

E1. Extend tick in rust/pg-session-resume/src/main.rs::run to reconcile claims and select the earliest eligible pending same-head round after stop state is coherent. Require stopped head, reviewed sidecar and latest lane head to agree, and validate the original worktree Git identity, clean state and current HEAD. Defer when RAM or prompt limits exclude launch. E2. For Claude and Codex, only a whole user-role message following the claim offset counts, with ordered text parts joined and equal to the prompt. Ignore assistant, tool and partial frames. For OpenCode, use the claim-bound wrapper exec receipt. Log resume and resume-acked once with matching launch/claim and reason, and a named refusal when eligibility fails. Keep named head/worktree refusals distinct: no-stop-head, no-reviewed-head, head-mismatch, head-superseded and no-lane-head. The slice’s test and systemd activation follow the shared-file ordering of findings, wrapper, resume and systemd evidence.

## Reuse

Use rust/pg-session-resume/src/contract.rs::parse_status, rust/pg-session-resume/src/persist.rs::write_lane_resume, rust/pg-session-resume/src/system.rs::transcript_path and rust/pg-session-resume/src/system.rs::codex_rollouts. Keep refusal and recovery in the Rust lifecycle tool. The feeder and pre-push slices consume the documented projections.

## Tests

- **X1 · E1 · B1 · new** — `rust/pg-session-resume/tests/resume.rs` / `eligible_round_resumes_same_handle_and_refuses_stale_head_or_worktree`. Drive the tick with a bound stopped record and findings. Check same handle, refusal of a replaced worktree and named refusals for invalid head/worktree/RAM.
- **X2 · E2 · B2 · new** — `rust/pg-session-resume/tests/resume.rs` / `claim_only_advances_on_exact_user_message_or_bound_exec`. Require an exact user message after the recorded offset or a wrapper exec receipt bound to the claim. Reject a receipt from an earlier offset or another claim.
- **X3 · E1 E2 · B2 · new** — `rust/pg-session-resume/tests/resume.rs` / `failed_launch_retries_three_times_without_consuming_the_round`. Recover a killed tick, observe one log line per transition and prove failed launches never consume the round or start a fresh session.
- **X4 · E2 · B2 · new** — `rust/pg-session-resume/tests/transcript.rs` / `multipart_message_quoting_the_findings_is_not_a_receipt`. Parse complete user frames and distinguish exact joined text from a user quoting the findings in a larger message.
- **X5 · E2 · B2 · new** — `rust/pg-session-resume/tests/transcript.rs` / `tool_result_and_assistant_quote_are_not_receipts`. Parse transcript fixture frames and verify role prevents acknowledgement.
- **X6 · E1 E2 · B2 · new** — `rust/pg-session-resume/tests/resume.rs` / `startup_activity_without_prompt_acceptance_does_not_consume_the_round`. Tick the claim after startup activity without an authoritative receipt and verify that resume.round has not advanced.
- **X7 · E1 E2 · B2 · new** — `rust/pg-session-resume/tests/resume.rs` / `live_launcher_that_ignores_argv_does_not_consume_the_round_after_grace`. Use a running Claude or Codex fixture with no matching transcript event. Advance fixture time beyond grace and verify no receipt or duplicate delivery.
- **X8 · E1 E2 · B2 · new** — `rust/pg-session-resume/tests/resume.rs` / `ack_after_writer_exited_keeps_identity_and_later_stop_records_gone`. Acknowledge an already exited fixture via durable evidence. Revisit its record and verify correct identity and stop reconciliation.

## Non-goals

Keep transport-specific wrapper launch internals in the wrapper slice. Keep native Codex transport, cross-host migration and gate changes independently owned.

## Acceptance

B1. Same handle and worktree resume only from the matching current head. B2. Claimed rounds survive restart and settle with exact receipts, preserving safe retries and feeder state.

Run `cargo test --offline --locked --manifest-path rust/Cargo.toml -p pg-session-resume`.

## Open questions

- Q1. Where may a low-RAM lane resume? A (default) Defer on the original host until it has capacity. B Add a separately ruled transfer with proof that the destination has the same session and worktree.
- Q2. How should an ambiguous unacknowledged claim settle after grace? A (default) Retain it for reconciliation until the wrapper or transcript resolves delivery. B Define an explicit recovery policy that still proves no duplicate prompt delivery before retry.

Resolve the docs-map placeholder through the repository fragment naming rule before dispatch. New source and test mappings must point to the documentation in the write set.
