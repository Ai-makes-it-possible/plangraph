# SESSION-CLOSE-RESUME-ON-FINDINGS

- plan_source. Supplied keeper item plangraph:SESSION-CLOSE-RESUME-ON-FINDINGS, batch sb13-1102, 2026-12-21 12.33 UTC. Brief SHA-256 3e877a3704b3561587b0539ced6326bd282df9be537d1538e94341fe95e7c300
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. ba7bb6f55cf528638ea13949d025e166d53a1d990db71ddffd96c51b41508826
- tree SHA-256. baf39b0cafac3b83b1f126ac188e43bb3e839d8c2c0ce2ab88065cccb8ddc808
- evidence_after_deploy. Required via S2. Exhibit a stop ID and later resume receipt at the same lane and handle.

## Objective

Resume the stopped writer on its reviewed-head findings and advance the round only on a claim-bound receipt.

## Decision sources

D-6826 slice 4. SESSION-CLOSE-FINDINGS-CONTRACT owns pairing and SESSION-CLOSE-LAUNCH-WRAPPER owns identity. docs/specs/FIX-ROUND-RESUME-THROUGH-SPAWNER.md requires host, session and worktree binding for native Codex, and docs/specs/LE-WRITER-RESPAWN-STARTS-FRESH-SESSION.md requires destination-saved identity. Fleet resume must retain those boundaries. The parent item mentions a host with free RAM, so a cross-host transfer needs a decision before changing the existing host boundary.

## State and ownership

The tick moves a stopped record to claimed, launched and acknowledged or failed. Persist claim ID, round, offset and worktree before spawn under the tick lock. Until acknowledgement, it remains stopped for the reaper and keeps the consumed round unchanged. A definite failure increments attempts once, with at most three attempts. An ambiguous claim remains reconcilable and cannot deliver again without proof. On verified acknowledgement, atomically save state=running, remove stopped_ts, retain resume.handle and the reviewed head, advance resume.round and store the settled claim and current runtime identity. Refresh launcher-produced PID/start from the verified child and Claude job identity from the matching roster when available. If the child already exited, retain its verified identity so a later stop detects gone. Activity and turn-end evidence must belong to the new invocation before idle stop is eligible. Remove both stale DONE eligibility and stale pending-stop authority by requiring a new current-launch status observation or the explicit runtime boundary after resume. Keep the receipt usable for the pre-push owner.

Publish the running lane marker after saving the canonical record. The marker carries state, lane, host, handle, session name, launch timestamp, launch run, monotonic transition sequence, round and historical last-stop identity. A new genuine launch supersedes old markers. For one launch, increment sequence on stop and acknowledgement, including a subsequent stop in the same second. Treat legacy stopped rows as sequence zero. Repair from both running and stopped canonical records, using launch identity and sequence, never replaying a stale stop over a running receipt. A crash between record and marker is repaired before the next tick evaluates a new stop. Use an idempotent log identity from launch and claim for resume and resume-acked.

Fence pending stop snapshots with the same lifecycle sequence in rust/pg-session-resume/src/persist.rs::read_pending. A legacy or stale sidecar from before the acknowledged resume cannot drive another stop. A DONE marker predating confirmed launch cannot stop the resumed session. Reap may record a new stop for an already gone verified child. For a live child require a fresh turn-end marker relative to the resumed invocation and valid inactivity age.

## Call paths

- E1. Extend tick in rust/pg-session-resume/src/main.rs::run to reconcile claims and select the earliest valid pending round after coherent stop state. Require the stopped HEAD, reviewed sidecar and latest lane HEAD to agree. Validate the original Git worktree identity, clean state and current HEAD. Defer for insufficient local RAM without creating an attempt. Refuse a legacy or tampered prompt outside the producer’s version-one UTF-8, NUL and size contract before launch, and ensure it cannot pin the reaper. Report the existing cause distinctions no-stop-head, no-reviewed-head, head-mismatch, head-superseded and no-lane-head. Report worktree-missing, worktree-replaced, worktree-dirty, ram-insufficient and prompt-invalid as applicable. Emit event=resume-deferred reason=ram-insufficient for the same round without consuming it and emit event=resume-refused reason=CAUSE for invalid head, worktree or payload. Deduplicate repeated unchanged causes.

- E2. For Claude and Codex accept one complete user-role event after the recorded transcript offset with joined text equal to the original prompt bytes. Ignore tool, assistant, partial or merely quoted events. For OpenCode require the same claim’s positive wrapper exec receipt. Acknowledge once. Prove the running/stopped marker projection and its repair under restart, including a later legitimate stop. Export a read-only settled receipt reader for the future Rust pre-push consumer. It accepts a trusted local launch identity, a lane and a round, checks the bound reviewed head and exact findings bytes, and returns structured acknowledgement facts or a reason.

## Reuse

Use rust/pg-session-resume/src/contract.rs::parse_status, rust/pg-session-resume/src/persist.rs::write_lane_resume, rust/pg-session-resume/src/system.rs::transcript_path and rust/pg-session-resume/src/system.rs::codex_rollouts. Keep refusal and recovery in the Rust lifecycle tool. The feeder and pre-push slices consume the documented projections.

Use rust/pg-session-resume/src/record.rs::Record::stopped as the current predicate to make false by clearing both stop indicators. Update rust/pg-session-resume/src/persist.rs::repair_lane_copies for the new sequence, and update the Fake Host in the same change as its required interface.

Read available memory through rust/pg-session-resume/src/host.rs::Host::mem_available_mb. Defer on an unavailable measurement as well as an insufficient one, and record which was observed. Carry the configured host floor into the tick rather than treating missing telemetry as free capacity.

## Tests

The renderer’s changed marker denotes a check affected by the implementation. The test status and tree label identify whether its function is new on this base.

- X1. E1, changed. cargo target resume::eligible_round_resumes_same_handle_and_refuses_stale_head_or_worktree. Asserts B1's observable. New test in rust/pg-session-resume/tests/resume.rs. Drive same-handle tick and assert the exact named head, worktree and RAM reasons. Low RAM leaves the stopped round pending with no attempt. A tampered prompt refuses without pinning the reaper.
- X2. E2, changed. cargo target resume::claim_only_advances_on_exact_user_message_or_bound_exec. Asserts B2's observable. New test in rust/pg-session-resume/tests/resume.rs. Require an exact user message after the recorded offset or a wrapper exec receipt bound to the claim. Reject a receipt from an earlier offset or another claim.
- X3. E2, changed. cargo target resume::failed_launch_retries_three_times_without_consuming_the_round. Asserts B2's observable. New test in rust/pg-session-resume/tests/resume.rs. Recover a killed tick, observe one log line per transition and prove failed launches never consume the round or start a fresh session.
- X4. E2, changed. cargo target transcript::multipart_message_quoting_the_findings_is_not_a_receipt. Asserts B2's observable. New test in rust/pg-session-resume/tests/transcript.rs. Parse complete user frames and distinguish exact joined text from a user quoting the findings in a larger message.
- X5. E2, changed. cargo target transcript::tool_result_and_assistant_quote_are_not_receipts. Asserts B2's observable. New test in rust/pg-session-resume/tests/transcript.rs. Parse transcript fixture frames and verify role prevents acknowledgement.
- X6. E2, changed. cargo target resume::startup_activity_without_prompt_acceptance_does_not_consume_the_round. Asserts B2's observable. New test in rust/pg-session-resume/tests/resume.rs. Tick the claim after startup activity without an authoritative receipt and verify that resume.round has not advanced.
- X7. E2, changed. cargo target resume::live_launcher_that_ignores_argv_does_not_consume_the_round_after_grace. Asserts B2's observable. New test in rust/pg-session-resume/tests/resume.rs. Use a running Claude or Codex fixture with no matching transcript event. Advance fixture time beyond grace and verify no receipt or duplicate delivery.
- X8. E2, changed. cargo target resume::ack_after_writer_exited_keeps_identity_and_later_stop_records_gone. Asserts B2's observable. New test in rust/pg-session-resume/tests/resume.rs. Verify acknowledgement after exit clears both live stop indicators, advances the round, and repairs a missing or stale lane marker to running. On a new idle stop, require a newer stopped sequence, even in the same second. Check marker identity, state, sequence and round after each transition.

## Non-goals

Keep transport-specific wrapper launch internals in the wrapper slice. Keep native Codex transport, cross-host migration and gate changes independently owned.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Same handle and worktree resume only from the matching current head. | X1 |
| B2 | E2 | Claimed rounds survive restart and settle with exact receipts, preserving safe retries and feeder state. | X2 X3 X4 X5 X6 X7 X8 |

Run the card’s check command: `for selected in 'binary(=resume) & test(=eligible_round_resumes_same_handle_and_refuses_stale_head_or_worktree)' 'binary(=resume) & test(=claim_only_advances_on_exact_user_message_or_bound_exec)' 'binary(=resume) & test(=failed_launch_retries_three_times_without_consuming_the_round)' 'binary(=transcript) & test(=multipart_message_quoting_the_findings_is_not_a_receipt)' 'binary(=transcript) & test(=tool_result_and_assistant_quote_are_not_receipts)' 'binary(=resume) & test(=startup_activity_without_prompt_acceptance_does_not_consume_the_round)' 'binary(=resume) & test(=live_launcher_that_ignores_argv_does_not_consume_the_round_after_grace)' 'binary(=resume) & test(=ack_after_writer_exited_keeps_identity_and_later_stop_records_gone)'; do cargo nextest run --offline --locked --manifest-path rust/Cargo.toml --no-tests=fail -p pg-session-resume -E "$selected" || exit $?; done`.

## Prerequisites for dispatch

The docs-map owner must land a separate policy change mapping rust/pg-session-resume/** to docs/SESSION-LIFECYCLE.md before this card is admitted. Compute the canonical fragment from that exact source pattern with rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path, and reconcile docs-map.d/unmapped.json if the mapping covers existing inventory paths.

The implementation card uses the already-landed mapping. It carries no unresolved fragment path or policy edit.

## Open questions

- Q1. Where may a low-RAM lane resume? A (default) Defer on the original host until it has capacity. B Add a separately ruled transfer with proof that the destination has the same session and worktree.
- Q2. How should an ambiguous unacknowledged claim settle after grace? A (default) Retain it for reconciliation until the wrapper or transcript resolves delivery. B Define an explicit recovery policy that still proves no duplicate prompt delivery before retry.

Resolve the docs-map placeholder through the repository fragment naming rule before dispatch. New source and test mappings must point to the documentation in the write set.
