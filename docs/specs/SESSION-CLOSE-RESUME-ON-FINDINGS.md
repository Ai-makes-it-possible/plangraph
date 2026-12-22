# SESSION-CLOSE-RESUME-ON-FINDINGS

- plan_source. Supplied keeper item plangraph:SESSION-CLOSE-RESUME-ON-FINDINGS, batch sb13-1102, 2026-12-21 12.33 UTC. Brief SHA-256 3e877a3704b3561587b0539ced6326bd282df9be537d1538e94341fe95e7c300
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. b4382406e29e9d5be26c6c1b479836d568f95814ce8981a609c2c31b178cc878
- tree SHA-256. ec2f53f5aed2238394807fcce8b08f0810ec166de64f94567b9aed2ff2e66ca2
- evidence_after_deploy. Required via S2. Exhibit a stop ID and later resume receipt at the same lane and handle.

## Objective

Resume the stopped writer on its reviewed-head findings and advance the round only on a claim-bound receipt.

## Decision sources

D-6826 slice 4. SESSION-CLOSE-FINDINGS-CONTRACT owns pairing and SESSION-CLOSE-LAUNCH-WRAPPER owns identity. docs/specs/FIX-ROUND-RESUME-THROUGH-SPAWNER.md requires host, session and worktree binding for native Codex, and docs/specs/LE-WRITER-RESPAWN-STARTS-FRESH-SESSION.md requires destination-saved identity. Fleet resume must retain those boundaries. The parent item mentions a host with free RAM, so a cross-host transfer needs a decision before changing the existing host boundary.

## State and ownership

The tick moves a stopped record to claimed, launched and acknowledged or failed. Persist claim ID, round, offset and worktree before spawn under the tick lock. Until acknowledgement, it remains stopped for the reaper and keeps the consumed round unchanged. Reserve one attempt number per durable launch claim, up to three total attempts per lane and findings round. Mark definite failure once for that attempt. An ambiguous claim remains reconcilable and cannot deliver again without proof. On verified acknowledgement, atomically save state=running, remove stopped_ts, retain resume.handle and the reviewed head, advance resume.round and store the settled claim and current runtime identity. Refresh launcher-produced PID/start from the verified child and Claude job identity from the matching roster when available. If the child already exited, retain its verified identity so a later stop detects gone. Activity and turn-end evidence must belong to the new invocation before idle stop is eligible. Remove both stale DONE eligibility and stale pending-stop authority by requiring a new current-launch status observation or the explicit runtime boundary after resume. Keep the receipt usable for the pre-push owner.

Publish the running lane marker after saving the canonical record. The marker carries state, lane, host, handle, session name, launch timestamp, launch run, monotonic transition sequence, round and historical last-stop identity. A new genuine launch supersedes old markers. For one launch, increment sequence on stop and acknowledgement, including a subsequent stop in the same second. Treat legacy stopped rows as sequence zero. Repair from both running and stopped canonical records, using launch identity and sequence, never replaying a stale stop over a running receipt. A crash between record and marker is repaired before the next tick evaluates a new stop. Use an idempotent log identity from launch and claim for resume and resume-acked.

Fence pending stop snapshots with the same lifecycle sequence in rust/pg-session-resume/src/persist.rs::read_pending. A legacy or stale sidecar from before the acknowledged resume cannot drive another stop. A DONE marker predating confirmed launch cannot stop the resumed session. Reap may record a new stop for an already gone verified child. For a live child require a fresh turn-end marker relative to the resumed invocation and an idle age at least Config.idle_s. Reuse the existing tick --idle-min value, default 30 minutes at rust/pg-session-resume/src/main.rs:109. A missing activity timestamp is not proof of idle. A new DONE uses the existing separate quiet setting.

## Call paths

- E1. Extend tick in rust/pg-session-resume/src/main.rs::run to reconcile claims and select the earliest valid pending round after coherent stop state. Require the stopped HEAD, reviewed sidecar and latest lane HEAD to agree. Validate the original Git worktree identity, clean state and current HEAD. Defer for insufficient local RAM without creating an attempt. Refuse a legacy or tampered prompt outside the producer’s version-one UTF-8, NUL and size contract before launch, and ensure it cannot pin the reaper. Report the existing cause distinctions no-stop-head, no-reviewed-head, head-mismatch, head-superseded and no-lane-head. Report worktree-missing, worktree-replaced, worktree-dirty, ram-insufficient and prompt-invalid as applicable. Emit event=resume-deferred reason=ram-insufficient for the same round without consuming it and emit event=resume-refused reason=CAUSE for invalid head, worktree or payload. Deduplicate repeated unchanged causes. Parse the new tick --resume-min-available-mib N using the existing numeric flag parser. Set a positive whole-MiB floor with default 2048, matching the fleet launcher’s 2 GiB fallback at rust/pg-spawnd/src/session/placement.rs:134–138. Keep it in the resume policy owned by the new module, separate from the stop/reap Config. A host that needs a higher floor supplies the tick override. Compare the reported available MiB immediately before claiming. Below the floor or unknown defers without an attempt. At the floor admission may proceed.

- E2. For Claude and Codex accept one complete user-role event after the recorded transcript offset with joined text equal to the original prompt bytes. Ignore tool, assistant, partial or merely quoted events. For OpenCode require the same claim’s positive wrapper exec receipt. Acknowledge once. Prove the running/stopped marker projection and its repair under restart, including a later legitimate stop. Export a read-only settled receipt reader for the future Rust pre-push consumer. It accepts a trusted local launch identity, a lane and a round, checks the bound reviewed head and exact findings bytes, and returns structured acknowledgement facts or a reason. Use Host::now for durable time comparisons in epoch seconds. The resume module owns fixed v1 defaults of 60 seconds for receipt grace and 60 seconds for minimum retry delay. Grace starts at the first recorded positive wrapper launch for the claim. A missing receipt at that boundary emits one resume-receipt-pending diagnostic. While the child is live or delivery is ambiguous, keep the same claim eligible for a late receipt without launching again. Retry on the first tick at least 60 seconds after a persisted definite failure that proves no findings were delivered, and only while fewer than three claims have been reserved. Persist failed_at in the same transition. An earlier tick or a backwards clock cannot authorize retry. A missing launch timestamp never turns ambiguous delivery into failure.

## Reuse

Use rust/pg-session-resume/src/contract.rs::parse_status, rust/pg-session-resume/src/persist.rs::write_lane_resume, rust/pg-session-resume/src/system.rs::transcript_path and rust/pg-session-resume/src/system.rs::codex_rollouts. Keep refusal and recovery in the Rust lifecycle tool. The feeder and pre-push slices consume the documented projections. Call the findings slice’s findings_rounds and read_findings_pair from contract.rs for the pending round and its exact payload. Reuse the launch slice’s read_claim_sidecar from launch.rs when settling the matching claim. Read deliver.rs as the producer reference. Resume shares the reader with the wrapper and does not parse pair files separately.

Use rust/pg-session-resume/src/record.rs::Record::stopped as the current predicate to make false by clearing both stop indicators. Update rust/pg-session-resume/src/persist.rs::repair_lane_copies for the new sequence, and update the Fake Host in the same change as its required interface.

Read available memory through rust/pg-session-resume/src/host.rs::Host::mem_available_mb. Defer on an unavailable measurement as well as an insufficient one, and record which was observed. Use the new tick’s policy value and its MiB units. rust/pg-session-resume/src/system.rs:202–205 converts the reported available KiB to MiB.

## Tests

The renderer’s changed marker denotes a check affected by the implementation. The test status and tree label identify whether its function is new on this base.

- X1. E1, changed. cargo target resume::eligible_round_resumes_same_handle_and_refuses_stale_head_or_worktree. Asserts B1's observable. New test in rust/pg-session-resume/tests/resume.rs. Drive the same-handle tick with exact head, worktree and RAM reason assertions. Exercise the default floor at 2047 MiB and 2048 MiB, an explicit higher override, and unknown RAM. Deferral leaves the same round pending without an attempt. A tampered prompt refuses without pinning the reaper.
- X2. E2, changed. cargo target resume::claim_only_advances_on_exact_user_message_or_bound_exec. Asserts B2's observable. New test in rust/pg-session-resume/tests/resume.rs. Require an exact user message after the recorded offset or a wrapper exec receipt bound to the claim. Reject a receipt from an earlier offset or another claim.
- X3. E2, changed. cargo target resume::failed_launch_retries_three_times_without_consuming_the_round. Asserts B2's observable. New test in rust/pg-session-resume/tests/resume.rs. With a fake clock and a recorded definite no-delivery failure, verify no retry after 59 seconds and the next claim at 60 seconds. Restart between attempts, repeat up to three total claims, and assert no fourth attempt, no consumed round and one log event per transition.
- X4. E2, changed. cargo target transcript::multipart_message_quoting_the_findings_is_not_a_receipt. Asserts B2's observable. New test in rust/pg-session-resume/tests/transcript.rs. Parse complete user frames and distinguish exact joined text from a user quoting the findings in a larger message.
- X5. E2, changed. cargo target transcript::tool_result_and_assistant_quote_are_not_receipts. Asserts B2's observable. New test in rust/pg-session-resume/tests/transcript.rs. Parse transcript fixture frames and verify role prevents acknowledgement.
- X6. E2, changed. cargo target resume::startup_activity_without_prompt_acceptance_does_not_consume_the_round. Asserts B2's observable. New test in rust/pg-session-resume/tests/resume.rs. Tick the claim after startup activity without an authoritative receipt and verify that resume.round has not advanced.
- X7. E2, changed. cargo target resume::live_launcher_that_ignores_argv_does_not_consume_the_round_after_grace. Asserts B2's observable. New test in rust/pg-session-resume/tests/resume.rs. Use a live Claude or Codex fixture with no matching transcript event. Tick at 59 and 60 seconds from positive launch. At 60 seconds emit one pending-receipt diagnostic while preserving the original claim and round. Later ticks neither relaunch nor consume it.
- X8. E2, changed. cargo target resume::ack_after_writer_exited_keeps_identity_and_later_stop_records_gone. Asserts B2's observable. New test in rust/pg-session-resume/tests/resume.rs. Verify acknowledgement after exit clears both stop fields, advances the round and repairs a stale marker to running. Record the newer stopped sequence on a later observation of the confirmed gone child, even in the same second. For a separate live child require current turn-end evidence and an activity age of at least the configured idle threshold. Test one second before and at the threshold. Check marker identity, state, sequence and round.

## Non-goals

Keep transport-specific wrapper launch internals in the wrapper slice. Keep native Codex transport, cross-host migration and gate changes independently owned.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Same handle and worktree resume only from the matching current head. | X1 |
| B2 | E2 | Claimed rounds survive restart and settle with exact receipts, preserving safe retries and feeder state. | X2 X3 X4 X5 X6 X7 X8 |

Run the card’s check command: `for selected in 'binary(=resume) & test(=eligible_round_resumes_same_handle_and_refuses_stale_head_or_worktree)' 'binary(=resume) & test(=claim_only_advances_on_exact_user_message_or_bound_exec)' 'binary(=resume) & test(=failed_launch_retries_three_times_without_consuming_the_round)' 'binary(=transcript) & test(=multipart_message_quoting_the_findings_is_not_a_receipt)' 'binary(=transcript) & test(=tool_result_and_assistant_quote_are_not_receipts)' 'binary(=resume) & test(=startup_activity_without_prompt_acceptance_does_not_consume_the_round)' 'binary(=resume) & test(=live_launcher_that_ignores_argv_does_not_consume_the_round_after_grace)' 'binary(=resume) & test(=ack_after_writer_exited_keeps_identity_and_later_stop_records_gone)'; do cargo nextest run --offline --locked --manifest-path rust/Cargo.toml --no-tests=fail -p pg-session-resume -E "$selected" || exit $?; done`.

## Prerequisites for dispatch

The docs-map owner registers the proposed keeper item plangraph:SESSION-CLOSE-DOCS-MAP and lands its mapping of rust/pg-session-resume/** to docs/SESSION-LIFECYCLE.md before this card is admitted. Compute the canonical fragment from that exact source pattern with rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path, and reconcile docs-map.d/unmapped.json if the mapping covers existing inventory paths.

The implementation card uses the already-landed mapping. It carries no unresolved fragment path or policy edit.

## Open questions

- Q1. Where may a low-RAM lane resume? A (default) Defer on the original host until it has capacity. B Add a separately ruled transfer with proof that the destination has the same session and worktree.
- Q2. How should an ambiguous unacknowledged claim settle after grace? A (default) Retain it for reconciliation until the wrapper or transcript resolves delivery. B Define an explicit recovery policy that still proves no duplicate prompt delivery before retry.
