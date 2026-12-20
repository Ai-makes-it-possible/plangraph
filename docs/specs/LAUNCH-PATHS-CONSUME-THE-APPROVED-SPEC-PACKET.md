# Bind launch and landing evidence to the approved spec packet

plan_source: Keeper digest for plangraph:LAUNCH-PATHS-CONSUME-THE-APPROVED-SPEC-PACKET, router rules 3.97 and 3.98 (D-6962 and D-6965), and D-7266
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: 173835049fb00484c86f0eec5d75c8b314381b064984208b9cee45c682247932
tree SHA-256: a9b257af20efbf5a93e1e76b465564d564dd172faf877eea0da75e99dbffebd4
evidence_after_deploy: Record one writer result, both reviewer results and the ordinary main-queue evidence check for a gated item, plus the refusal for replay under a different packet.

## Objective

Require the approved spec packet on every spec-gated launch and carry its digest, claim epoch and exact head into the counted evidence.

## Decision sources

- Rules 3.97 and 3.98 make the approved spec set the source of launch briefs. Depend on SPEC-RENDER-VALIDATES-THE-SET-AND-RENDERS-THREE-BRIEFS for validated packet bytes, digest and role brief. Re-anchor on that interface before implementation. Fetch the approval and spec-required classification through the authenticated plan source for each qualified item. Expected digests come from that approval, not unchecked request metadata, a branch path, a current checkout or a model's response. The writer's starting comparison head is recorded at launch. The writer result binds the resulting exact commit separately. Reviewer and landing tuples must match the actual reviewed head.
- The pinned base already projects typed card facts in `rust/plangraph-cli/src/batch_size.rs::read_design`, and feeder spec admission reads only file lists in `rust/plangraph-cli/src/feeder/specs.rs::with_spec_write_sets`. Neither proves approval. The Python brief fills missing fields at `src/plangraph/review/prompt.py::render_brief`. Keep the legacy fallback only for explicit non-gated migration items. A missing or unreadable gating decision does not classify an item as legacy.
- A binding is keyed by registered repo and full item key. It contains approved spec commit and its packet digest, positive claim epoch from the authenticated claim response, base where applicable, and the relevant exact head. Sort member tuples deterministically. Each gated member of a mixed batch gets its own tuple. A shared head or matching slug cannot substitute for another item or another epoch. D-7266 uses current queue evidence for ordinary PRs; the legacy train receipt reader still enforces the same tuple where it remains in use.
- D-7220 keeps production feeder use in dry mode until the pipeline is proven. Verify the feeder branch in shadow mode and exercise an authorized attended launch for live evidence. D-7267 governs ordinary main-queue settlement.

## State and ownership

Keep the immutable binding in the launch card and durable private writer run request. Review groups and retry records reference that binding, preserving the original request when a worker is forwarded or restarted. A normal resume of the same claim uses the same approved bytes. A new claim, change of approved digest or changed review head requires a fresh binding and new evidence. Dry run validates and previews the packet without writing approval. Refuse malformed or incomplete input before reserving or forwarding; if a claim already exists, invoke the established pre-dispatch compensation. Invalid result lines are retained for diagnosis but cannot enter the counted store. Use existing atomic receipt persistence and no competing approval store.

## Call paths

1. Batch brief and feeder use the renderer's approved writer brief and write set. Replace `batch_size.rs::brief` gated raw design input and `rust/plangraph-cli/src/feeder/specs.rs` worktree-only loading. In `rust/plangraph-cli/src/feeder/workflow.rs`, obtain item epochs from the existing claim response and attach validated bindings before `feeder::spawn`. Apply the same validation to attended CLI, MCP explicit writer, queue, fix and resume at the shared spawn boundary. Preserve forwarding and revalidate at destination, using the admitted payload and authorized receipt. `lane_admit.rs` is the native final admission door. Compatibility `SpawnService.spawn` delegates through one Rust call in its existing path so a direct CLI launch has no alternate authorization.
2. Ordinary review at `review.rs` uses the approved review brief for each gated item and binds the real head before `review_dispatch.rs::spawn_one_seat`. Use the same projection for native split/preview and review retries in `review_part_scope.rs` and `native_writer_review.rs::review_prompt`. For compatibility and fixer callers of `render_brief`, pass the role and typed renderer context to the Rust bridge on one Python call line after deleting the replaced assembly routine. Preserve existing role template content, quoted evidence and explicit legacy fallback. A gated missing field gets a named refusal instead of filler text.
3. Writer and reviewer results echo the admitted `spec_sha256` for each gated key, alongside the actual head. Compare the echo to the launcher-owned binding, never to another model response. Validate ordinary results in `review_outcome.rs::evaluate_seat_record` and split results in `review_part_acceptance.rs::validate_review_join_with_families`. Reused votes require existing proof of unchanged examined content and the same key, approved digest and epoch. If any component changes, the portion needs a new vote even if the diff hash is identical.
4. The landing acceptance reader at `rust/plangraph-cli/src/land/accept.rs` compares each gated item to the current approved packet and claim tuple alongside normal exact-head checks. Keep the ordinary queue-facing approval payload and legacy Keeper evidence check consistent through the Rust validator. At `store_merge_locks.py::require_train_review` replace the final validation condition with one Rust validation call, keeping the trusted seat adapter read. Approval must use the durable counted evidence and the expected protected tuple. Leave queue policies and legacy GO authority as they stand.

## Reuse

Use the prerequisite renderer's validation and digest bytes once, and the existing role prompt ingress, batch member representation, claim compensation, exact-head and split verifier. Keep the protected registration and launch policy sources as decision authorities. Use the one validated Rust tuple everywhere; the Python compatibility paths each carry one invocation and deletions under D-7207.

## Tests

- `spec_gated_writer_entrypoints_refuse_missing_fields_before_launch` drives batch brief, feeder preview, native MCP and explicit compatibility dispatch fixtures with an approved packet and incomplete variants. Named failures leave zero starts and no reusable admission. Explicit legacy entries still receive their normal brief.
- `writer_and_review_results_preserve_exact_packet_bindings` exercises writer output, ordinary paired receipt, split review, forwarded execution and resumed request. Plant a forged digest echo, changed epoch and wrong head, and assert each refuses at the first consuming boundary.
- `landing_refuses_a_previous_packet_even_at_the_same_head` drives ordinary acceptance and the compatibility train gate with a stale approved packet and an otherwise passing seat. Cover a multi-item receipt with one mismatched member and partitioned approval. The baseline accepts evidence without the missing tuple comparison.

## Non-goals

No new resource routing policy, approval authority, packet renderer or claim transaction API. CLAIM-IS-CONDITIONAL-ON-THE-APPROVED-SPEC-REVISION owns the claim-time mutation condition.

## Acceptance

Run the card checks. On an authorized deployed gated item, capture the approved digest, writer result and reviewed exact head, two distinct-family outcomes under the same binding and the checked landing receipt. Repeat validation on that exact head with a different approved spec or claim epoch and require a named mismatch before it can count. A compatibility report without a validated packet cannot satisfy the gated case.
