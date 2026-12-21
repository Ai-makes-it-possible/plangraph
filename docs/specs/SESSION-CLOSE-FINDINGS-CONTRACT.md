# SESSION-CLOSE-FINDINGS-CONTRACT

- plan_source. Supplied keeper item plangraph:SESSION-CLOSE-FINDINGS-CONTRACT, batch sb13-1102, 2026-12-21 12.33 UTC. Brief SHA-256 3e877a3704b3561587b0539ced6326bd282df9be537d1538e94341fe95e7c300
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 4f59ed8eb19444280f8ecd9eb0841d8af191d8fef14564c040d492b107f197bf
- tree SHA-256. d8d50d192db928a2f1100ca26499fd547af5007e03292429f6b0bd08e6203aec
- evidence_after_deploy. Deploy the updated binary with later resume support, or record no early activation.

## Objective

Publish numbered exact-head findings atomically and keep sessions with pending eligible work alive.

## Decision sources

D-6826 slice 2. rust/pg-session-resume/src/contract.rs::parse_status makes the latest HEAD authoritative, including a malformed line clearing an earlier value. rust/pg-session-resume/src/engine.rs::reap_idle currently has no findings check. Add that check to the stop slice contract in docs/SESSION-LIFECYCLE.md.

## State and ownership

Only deliver allocates and publishes rounds. The lane name is 1–128 ASCII bytes, starts with an alphanumeric byte and then accepts alphanumerics, hyphen and underscore. In the resolved lane-status directory use <lane>.findings.<round>.head and <lane>.findings.<round>.txt with a ten-digit zero-padded decimal round, starting at 0000000001. The .head body is exactly 40 lowercase hexadecimal digits and one LF. Reserve the number after the highest recognized .head or .txt, including orphans. The highest legal round is 9999999999. Return findings-round-exhausted when that number is already reserved. Keep both files immutable. Hold the stable sibling <lane>.findings.lock for allocation, validation against the latest status head and publication. Never rename or unlink the lock file. Each payload uses a private same-directory temporary file, file sync and atomic rename. Sync the directory after the sidecar rename before publishing the prompt, then sync again after the prompt rename before returning success. An orphan head reserves its number and does not deliver. Head durability precedes prompt visibility even after a host crash.

## Call paths

- E1. Dispatch pg-session-resume deliver --lane LANE --head HEAD --findings FILE [--pr-dir DIR] from rust/pg-session-resume/src/main.rs::run before global tick lock acquisition. Resolve DIR through the existing lane-status root configuration. Require a regular bounded input file, 1–65536 bytes, valid UTF-8, without NUL, and keep its original bytes including trailing LF. Validate before creating either round file. Require the latest valid lane HEAD to match the request. An absent or unreadable lane status file is lane-status-unavailable. A readable file whose latest HEAD is absent or malformed is lane-head-invalid. Print the round after both directory syncs. Report invalid-lane, invalid-head, lane-status-unavailable, lane-head-invalid, lane-head-mismatch, findings-round-exhausted, invalid-prompt-encoding, prompt-contains-nul, prompt-too-large, invalid-prompt-input, findings-lock-busy, findings-lock-io or findings-publish-io and exit nonzero on refusal. If publication is uncertain, the caller checks the numbered pair before retry.

- E2. Validate rust/pg-session-resume/src/record.rs::Record::lane through the contract lane validator before deriving a status or lock path. For a missing or out-of-grammar lane, keep the session and use the existing refusal-deduplication path with invalid-lane. While holding the tick lock, reap acquires the lane lock without waiting. Keep that same guard through the final pending-round check, stop call, and its result recording. Release it on every return. For terminate this includes the existing exit wait at rust/pg-session-resume/src/system.rs:12. A concurrent deliver may therefore return findings-lock-busy after its two-second bound. On that definite busy result no round was reserved and the producer may retry after the stop finishes. Busy or unreadable reap-lock evidence defers stop with findings-lock-busy or findings-lock-io. Use a validated matching round above the record round to protect the lane. A stale sidecar or invalid payload supplies no pending-round proof. Missing or malformed status or sidecar refuses delivery and reports its cause. Readers accept a complete pair only after revalidating its exact head and payload.

SESSION-CLOSE-FINDINGS-CONTRACT introduces two shared public functions in the existing rust/pg-session-resume/src/contract.rs module, which the binary and library tests can import. Proposed signatures are `findings_rounds(pr_dir: &Path, lane: &str) -> Result<Vec<u64>, FindingsError>` and `read_findings_pair(pr_dir: &Path, lane: &str, round: u64, expected_head: &str) -> Result<Option<String>, FindingsError>`. Return sorted unique reserved round numbers including orphans. The pair reader returns None for a missing partner, an error for malformed, unreadable or mismatching input, and Some(prompt) only after validating the sidecar and exact payload. Validate the lane before filesystem access and match the complete filenames. Reuse the same lane, round and payload validation in deliver. The wrapper passes the head bound to the claim. The tick and reaper obtain their expected head from existing status-aware eligibility checks. The shared reader validates each pair and owns no stop or publication locks.

## Reuse

Reuse rust/pg-session-resume/src/contract.rs::parse_status and rust/pg-session-resume/src/record.rs::write_private for atomic payload writes, adding the required directory durability in the producer. Extend rust/pg-session-resume/src/lock.rs with a result-bearing stable-lock acquisition path. Deliver retries only a definite busy result for up to two seconds with 25 ms sleeps and returns findings-lock-busy on expiry. An open or lock I/O error returns findings-lock-io immediately. Reap uses the same classifier without waiting. Deliver takes only the lane lock, so a tick holding the global lock cannot silently suppress publication.

## Tests

The renderer’s changed marker denotes a check affected by the implementation. The test status and tree label identify whether its function is new on this base.

- X1. E1, changed. cargo target deliver::deliver_numbers_rounds_and_writes_the_sidecar. Asserts B1's observable. New test in rust/pg-session-resume/tests/deliver.rs. Drive deliver while another process holds the global tick lock. Verify flags, normalized filenames, head bytes, prompt bytes, directory-sync order and numbering after a sidecar-only interruption.
- X2. E1, changed. cargo target deliver::concurrent_producers_never_share_a_round. Asserts B1's observable. New test in rust/pg-session-resume/tests/deliver.rs. Start two producers with bounded lock contention and require two unique complete pairs. Force lane-lock timeout and I/O error separately, asserting nonzero and their distinct diagnostics.
- X3. E2, changed. cargo target findings_reap::pending_round_keeps_session_from_reaping. Asserts B2's observable. New test in rust/pg-session-resume/tests/findings_reap.rs. Exercise matching, wrong-head and malformed pairs through reap_idle. Try an out-of-grammar cwd-derived lane and require invalid-lane without opening a status or lock path. In a blocking stop fixture require the lane lock to remain held during the termination call and to release on return.
- X4. E1, changed. cargo target deliver::deliver_refuses_bad_input. Asserts B1's observable. New test in rust/pg-session-resume/tests/deliver.rs. Assert nonzero and exact named refusals for invalid lane/head, missing or unreadable status, invalid latest HEAD, exhausted round space, missing or empty payload, malformed UTF-8, NUL and the first byte past 65536. Existing pairs stay unchanged and refusal creates no pair.
- X5. E2, changed. cargo target contract::malformed_latest_head_authorizes_nothing. Asserts B2's observable. New test in rust/pg-session-resume/tests/contract.rs. Evaluate the pending-pair contract with a valid status HEAD followed by a malformed one and assert a named refusal.

## Non-goals

Leave launch, resume and receipt ownership to subsequent slices.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The serialized producer publishes durable exact-head pairs, refuses invalid inputs, and distinguishes contention from I/O errors without silently reporting success. | X1 X2 X4 |
| B2 | E2 | Reaping protects only a complete eligible pending round and refuses uncertain publication without granting delivery. | X3 X5 |

Run the card’s check command: `for selected in 'binary(=deliver) & test(=deliver_numbers_rounds_and_writes_the_sidecar)' 'binary(=deliver) & test(=concurrent_producers_never_share_a_round)' 'binary(=findings_reap) & test(=pending_round_keeps_session_from_reaping)' 'binary(=deliver) & test(=deliver_refuses_bad_input)' 'binary(=contract) & test(=malformed_latest_head_authorizes_nothing)'; do cargo nextest run --offline --locked --manifest-path rust/Cargo.toml --no-tests=fail -p pg-session-resume -E "$selected" || exit $?; done`.

## Prerequisites for dispatch

The docs-map owner registers the proposed keeper item plangraph:SESSION-CLOSE-DOCS-MAP and lands its mapping of rust/pg-session-resume/** to docs/SESSION-LIFECYCLE.md before this card is admitted. Compute the canonical fragment from that exact source pattern with rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path, and reconcile docs-map.d/unmapped.json if the mapping covers existing inventory paths.

The implementation card uses the already-landed mapping. It carries no unresolved fragment path or policy edit.

Land this format before the wrapper. Serialize shared capabilities.toml edits with the review-search owner and the later lifecycle slices.
