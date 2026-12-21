# PIPELINE-LEG-CONFORMANCE-MODE

- plan_source. Supplied item contract in spec batch sb6. Plan M2, D-r and KE1. SHA-256 of the supplied title 6e162ceaf8781cf92cd34eda3f26c9556e0f3bd88b1dc5f1b63af6473f7535a9
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. b9c638d296d1c02d99000e6f8fd9b3cb2ab3f2ce4847fca7297645f885f2f671
- tree SHA-256. 41de0930aef66ba7dc65b8b1e4c1cefdd6b32888081192165ef2a41f5e1be562
- evidence_after_deploy. Record the independent KE1 comparison and a reviewed replay of all three modes. Publish a redacted mode/revision and attempted-leg audit only after separate rollout approval.

## Objective

Resolve a project preference mode once for managed G0a landing-review candidates and carry its disposition through protected settlement.

## Decision sources

M2 and D-r relax ordinary job preferences only. docs/specs/PIPELINE-REVIEW-CHOKE-POINTS.md:29–37,81 limits G0a to the attended landing-review path and defers writer W4/Temporal, placed sender, native writer/cache and other review senders to G0b. Require the G0a implementation and M1/G1/G2b inputs before dispatch. Compare KE1 with independent evidence and pin the owner-order, attempt and serving-identity sources at that base. The default project mode is off. Owner orders and actual attempt pins bind in every mode.

The independent KE1 comparison is an explicit design approval prerequisite. Check owner-order resolution, actual serve identity and attempt pins at every listed caller before accepting the write set or starting implementation.

## State and ownership

The protected Keeper G0a service resolves off, warn or enforce once per project-policy revision. Bind the result to the scoped attempt and carry it through the managed route and receiving spawner. Off records the admitted actual leg. Warn also records planned and actual legs and families. Enforce refuses a preference mismatch before carrier creation. Preserve existing authorization, privacy, serving identity, writer overlap and independence checks for every actual candidate, replacement and restart in this route. A training or unclassified candidate receives zero private payloads. Keep a relaxed positive vote provisional until locked settlement proves enforced per-part T2 coverage and the other action prerequisites.

## Call paths

- E1. Use the protected Keeper G0a review-actions ingress registered by keeper_policy.rs::run to resolve and validate the project preference revision. Pass the typed result into the managed proposal from worker-core/src/review_part_client.rs::dispatch_review_parts.
- E2. Apply the M2 hook in worker-core/src/review_admission.rs::admit_and_dispatch before any carrier. The managed review_part_executor.rs checks the same binding against each actual candidate, replacement or restart.
- E3. Persist the disposition through worker-core/src/review_part_acceptance.rs::validate_vote and require locked promotion through review_authorization.rs::authorize_review_action. Preserve authenticated blocking dissent and exact attempt and scope proof.

## Reuse

Use G0a protected transport, part and attempt scope, canonical leg/family eligibility and the existing per-part authorization transaction. Its prerequisites own creation and docs maps for their admission and action modules. Rebase the write set after that work and verify those mappings. Keep the resolver and focused tests at most 400 lines each.

The native Keeper service owns action registration. The merge-refresh preview's Python binding stays outside the managed G0a send, vote and settlement chain.

## Tests

- X1. E1, changed. cargo target keeper_leg_conformance::keeper_and_managed_route_share_one_project_mode. Asserts B1's result. New CLI integration test drives the Keeper service and managed route fixtures for default off, warn, enforce and a mismatched revision.
- X2. E2, changed. cargo target pg_spawnd::managed_attempt_hard_guards_survive_all_modes. Asserts B2's result. Exercise the managed carrier and actual receiver for owner order, attempt pin, silent substitution, overlap, authorization and zero payload on unclassified or training candidates. Replay replacement and restart.
- X3. E3, changed. cargo target pg_worker_core::managed_relaxed_vote_requires_enforced_part_coverage. Asserts B3's result. New worker-core unit test exercises the G0a vote and locked action hooks. Inspect persisted planned and actual leg/family and provisional disposition. Require per-part T2, reject incomplete or wrong-scope coverage and preserve authenticated dissent.

## Non-goals

G0b owns writer and generic spawner preference enforcement, including native review record processing and ordinary review retry. Maintain current G0a hard guards in every mode.

D-7207 keeps Python frozen. Implement behavior and tests in Rust.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test keeper_leg_conformance && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd managed_attempt_hard_guards_survive_all_modes && cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --lib managed_relaxed_vote_requires_enforced_part_coverage`.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The default is off. The verified revision and the same mode reach the managed parts proposal. Unbound metadata refuses. | X1 |
| B2 | E2 | The actual managed attempt follows off, warn or enforce and honors hard guards and payload rules on initial launch, replacement and restart. | X2 |
| B3 | E3 | The protected vote retains its disposition and locked settlement promotes it only with enforced T2 coverage and the other required proof. | X3 |

## Open questions

- Which protected project configuration owns the mode after the independent KE1 comparison? Default: protected G0a project policy with a pinned revision. Option: use an existing protected route policy with the same authority and attempt binding.
- When can writer preferences participate? Default: defer their G0b integration until its approved hook and parity evidence exist. Option: split the writer replay into the approved G0b implementation item. This card covers live managed reviewer attempts.

Defaults are proposals for design approval. Dispatch waits for approval of choices that change scope or authority.

## Documentation coverage

Create one canonical fragment per numbered rule. Each fragment path in the tree is the lowercase SHA-256 of its source path followed by .map. Write the corresponding rule with one trailing newline.

1. `rust/plangraph-cli/tests/keeper_leg_conformance.rs -> docs/REVIEW-METHOD.md`
2. `rust/worker-core/src/leg_conformance.rs -> docs/REVIEW-METHOD.md`
3. `rust/worker-core/src/review_authorization/leg_conformance_tests.rs -> docs/REVIEW-METHOD.md`
