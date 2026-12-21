# SESSION-CLOSE-FINDINGS-CONTRACT

- plan_source. Supplied keeper item plangraph:SESSION-CLOSE-FINDINGS-CONTRACT, batch sb13-1102, 2026-12-21 12.33 UTC. Brief SHA-256 3e877a3704b3561587b0539ced6326bd282df9be537d1538e94341fe95e7c300
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 05d6d99cd03738ff3bdd0e7b3bc24145031e4d35e8c9967a63335a742eb03f98
- tree SHA-256. 1d0d65dff7ea996f6cbd04e6151075a7a3be21ea5ee1ea1e48f20a7144d15511
- evidence_after_deploy. Deploy the updated binary with later resume support, or record no early activation.

## Objective

Publish numbered exact-head findings atomically and keep sessions with pending eligible work alive.

## Decision sources

D-6826 slice 2. rust/pg-session-resume/src/contract.rs::parse_status makes the latest HEAD authoritative, including a malformed line clearing an earlier value. rust/pg-session-resume/src/engine.rs::reap_idle currently has no findings check. Add that check to the stop slice contract in docs/SESSION-LIFECYCLE.md.

## State and ownership

Only deliver allocates and publishes rounds. The lane name is 1–128 ASCII bytes, starts with an alphanumeric byte and then accepts alphanumerics, hyphen and underscore. In the resolved lane-status directory use <lane>.findings.<round>.head and <lane>.findings.<round>.txt with a ten-digit zero-padded decimal round, starting at 0000000001. The .head body is exactly 40 lowercase hexadecimal digits and one LF. Reserve the number after the highest recognized .head or .txt, including orphans. Refuse exhaustion. Keep both files immutable. Hold the stable sibling <lane>.findings.lock for allocation, validation against the latest status head and publication. Never rename or unlink the lock file. Each payload uses a private same-directory temporary file, file sync and atomic rename. Sync the directory after the sidecar rename before publishing the prompt, then sync again after the prompt rename before returning success. An orphan head reserves its number and does not deliver. Head durability precedes prompt visibility even after a host crash.

## Call paths

- E1. Dispatch pg-session-resume deliver --lane LANE --head HEAD --findings FILE [--pr-dir DIR] from rust/pg-session-resume/src/main.rs::run before global tick lock acquisition. Resolve DIR through the existing lane-status root configuration. Require a regular bounded input file, 1–65536 bytes, valid UTF-8, without NUL, and keep its original bytes including trailing LF. Validate before creating either round file. Require the latest valid lane HEAD to match the request. Print the round after both directory syncs. Report invalid-lane, invalid-head, lane-head-mismatch, invalid-prompt-encoding, prompt-contains-nul, prompt-too-large, invalid-prompt-input, findings-lock-busy, findings-lock-io or findings-publish-io and exit nonzero on refusal. If publication is uncertain, the caller checks the numbered pair before retry.

- E2. While holding the tick lock, reap acquires the lane lock without waiting and keeps it through the last pending-round check and stop decision. Busy or unreadable lock evidence defers stop and gets a named diagnostic. Use a validated matching round above the record round to protect the lane. A stale sidecar or invalid payload supplies no pending-round proof. Missing or malformed status or sidecar refuses delivery and reports its cause. Readers accept a complete pair only after revalidating its exact head and payload.

## Reuse

Reuse rust/pg-session-resume/src/contract.rs::parse_status and rust/pg-session-resume/src/record.rs::write_private for atomic payload writes, adding the required directory durability in the producer. Extend rust/pg-session-resume/src/lock.rs with a result-bearing stable-lock acquisition path. Deliver retries only a definite busy result for up to two seconds with 25 ms sleeps and returns findings-lock-busy on expiry. An open or lock I/O error returns findings-lock-io immediately. Reap uses the same classifier without waiting. Deliver takes only the lane lock, so a tick holding the global lock cannot silently suppress publication.

## Tests

The renderer’s changed marker denotes a check affected by the implementation. The test status and tree label identify whether its function is new on this base.

- X1. E1, changed. cargo target deliver::deliver_numbers_rounds_and_writes_the_sidecar. Asserts B1's observable. New test in rust/pg-session-resume/tests/deliver.rs. Drive deliver while another process holds the global tick lock. Verify flags, normalized filenames, head bytes, prompt bytes, directory-sync order and numbering after a sidecar-only interruption.
- X2. E1, changed. cargo target deliver::concurrent_producers_never_share_a_round. Asserts B1's observable. New test in rust/pg-session-resume/tests/deliver.rs. Start two producers with bounded lock contention and require two unique complete pairs. Force lane-lock timeout and I/O error separately, asserting nonzero and their distinct diagnostics.
- X3. E2, changed. cargo target findings_reap::pending_round_keeps_session_from_reaping. Asserts B2's observable. New test in rust/pg-session-resume/tests/findings_reap.rs. Exercise a matching pending round, old and wrong-head rounds, and malformed latest HEAD via reap_idle.
- X4. E1, changed. cargo target deliver::deliver_refuses_bad_input. Asserts B1's observable. New test in rust/pg-session-resume/tests/deliver.rs. Refuse invalid lane/head and missing or empty input, malformed UTF-8, NUL and the first byte past 65536. Verify zero visible prompt/sidecar pairs for those inputs.
- X5. E2, changed. cargo target contract::malformed_latest_head_authorizes_nothing. Asserts B2's observable. New test in rust/pg-session-resume/tests/contract.rs. Evaluate the pending-pair contract with a valid status HEAD followed by a malformed one and assert a named refusal.

## Non-goals

Leave launch, resume and receipt ownership to subsequent slices.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The serialized producer publishes durable exact-head pairs, refuses invalid inputs, and distinguishes contention from I/O errors without silently reporting success. | X1 X2 X4 |
| B2 | E2 | Reaping protects only a complete eligible pending round and refuses uncertain publication without granting delivery. Land the docs-map and format contract before the wrapper. Serialize shared capability-registry edits with the review-search owner while the lifecycle slices share capabilities.toml. | X3 X5 |

Run the card’s check command: `for selected in 'binary(=deliver) & test(=deliver_numbers_rounds_and_writes_the_sidecar)' 'binary(=deliver) & test(=concurrent_producers_never_share_a_round)' 'binary(=findings_reap) & test(=pending_round_keeps_session_from_reaping)' 'binary(=deliver) & test(=deliver_refuses_bad_input)' 'binary(=contract) & test(=malformed_latest_head_authorizes_nothing)'; do cargo nextest run --offline --locked --manifest-path rust/Cargo.toml --no-tests=fail -p pg-session-resume -E "$selected" || exit $?; done`.

## Prerequisites for dispatch

The docs-map owner must land a separate policy change mapping rust/pg-session-resume/** to docs/SESSION-LIFECYCLE.md before this card is admitted. Compute the canonical fragment from that exact source pattern with rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path, and reconcile docs-map.d/unmapped.json if the mapping covers existing inventory paths.

The implementation card uses the already-landed mapping. It carries no unresolved fragment path or policy edit.
