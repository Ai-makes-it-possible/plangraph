# LAB-PROFILE-NO-TRAINING-LEGS-AND-JAILED-WRITERS

- plan_source: Accepted pipeline plan v1.1, §5 F2, §§7 and 12; MAP2 F2, keeper done criteria, D2a, D2b, frozen R1.1/C1 and plan review r1–r4.
- base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (stack on CLAIM-IS-CONDITIONAL-ON-THE-APPROVED-SPEC-REVISION if unlanded, under D-7251; a seat policy uses the existing lab gate and the G0/G2b admission hooks once available).
- card SHA-256: 8eec919d52a0fc375a988abeb389df70f88640bc791d0747e773142ebad464ab
- tree SHA-256: bcf68dd7465d0fe50cc76d230aa0c84d5a5b095da90208933c5dad78822193e8
- evidence_after_deploy: Attach four independently reviewed binding records and the Step 0 accepted or refused summary, with source revision and one reserve/settle trace per scope.

## Objective

Verify the four R1.1/C1 bindings and execute deterministic Step 0 under sealed evidence and receipt-based nested-call budget admission.

## Decision sources

D2a/D2b were checked against `native_writer_lab.rs::run_lab_gate`, `seat_admission.rs`, `rust/worker-core/src/writer_salvage.rs::export_salvage` and `writer_families.rs::writer_families`. Those are partial bindings. Bind the frozen C1 adapter schema version and source digest, F1 goal/approved revision, admitted attempt, candidate workspace, host group, image, resolver and evidence digests in a versioned manifest. Take matching digest values from the operator-supplied bundle, validate against checked-in synthetic schema mapping and seal raw evidence before parse. Imports are untrusted evidence. Four separate `ExperimentBindingV1` records carry ID, producer revision and policy, manifest digest, executed command/trace, observed result, limitations and independent reviewed evidence reference. All four must pass before any paid call.

- PG-B01 uses existing seat admission and process-group occupancy. Prove distinct workspaces and attempts, serialized persistent seat, concurrent host cap, capacity retained for live descendants and reconciliation after cancellation/restart.
- PG-B02 uses the existing Linux lab profile, filtered carrier and separate evaluator. Refuse private training or unclassified legs and listed data during prompt assembly. Record effective permissions, image and handle control. Candidate read/write operations cannot access hidden fixture data or inherited handles; legitimate evaluator can read it. Step 0 includes valid, semantic-shortcut and degraded controls. Windows eligibility needs equivalent proof.
- PG-B03 uses existing salvage as an input, plus the precise format it lacks: exact base, staged/index and unstaged/worktree manifests with path/type/mode/content digests, deletion, rename and eligible untracked bytes. Capture only once whole process group is quiescent and Git locks are clear. Restore exact bytes in a disposable owned worktree and validate both manifests. Reset checks ownership and uses existing scoped untracked/cache rules. Record provenance and bounded cache usage, and preserve active work and evidence.
- PG-B04 uses the protected resolver/family matrix and witnessed canonical family. Allow eligible economical inner dispatch and only the bounded one-shot outer gate for frontier. An independent reviewer must be outside all material author families, including aliases. Unknown author provenance or no eligible reviewer parks the step. The sealed candidate and mutation evidence prove complexity and eligibility; unknown mutations block advancement.

## State and ownership

The runner owns an append-only versioned campaign ledger under its existing private state root and a single locked atomic reservation transaction per campaign. Reserve integer minor-currency maximums and declared token/resource caps against attempt, wave and campaign together before the first or any nested payable call. Include cancellation latency and non-token charges. Attempt elapsed time starts at admission and includes waits. Take the idempotency key from the attempt/frozen stage/logical call; provider transport retries reuse that key and receipt. Shared setup and outer review have preregistered ownership, allocated once. An unknown-cost result retains the reservation and stops further payable calls for the same attempt. An authoritative settlement verified against that receipt or independently verified provider expiry releases only demonstrably unused amounts. Expiry with no proof keeps the hold. A breach records terminal stop; only unused scopes and the already closed process-group slot release. Crashes recover from durable records and resolve ambiguity before retry. Dry runs neither reserve nor start a model call.

## Call paths

Use the lab writer's route, native and nested payable call entry, evaluator and explicit retry/resume through the runner's shared admission callback. Run `pg-spawnd lab step-zero --bundle DIR` on synthetic no-charge fixtures first, with clean, semantic shortcut and degraded arms under the uniquely frozen baseline. Admission applies to E09–E13 and E18/E23 wherever accepting a lab seat or re-seat. PG-B04 uses validated B05/B10 evidence through existing reviewed policy hooks and confers no ordinary review credit. Host paths missing admission refuse paid lab work. Existing evaluator launch and evidence receipt interfaces carry the policy and attempt. C1 approval is for the method. Live selection, budget and margin are owner question 6.4 and need independent binding review under plan §9.

## Reuse

Reuse `native_writer_lab.rs`, `seat_admission.rs`, `reconcile_slots.rs`, `writer_salvage.rs`, common canonical author attribution and the ordinary review/GO policy at the established hook. Use private atomic publication from `run/record_io.rs`. Preserve existing lab allowlist, isolation and direct fixture-denial tests. No broad carrier or vote rewrite is required. Existing review gate policy changes, if needed to install the lab hook, carry `Gate-Edit: D-7247`. Use the shared hooks supplied by G0/G2b if unlanded, under D-7251, for admission and credit checks.

## Tests

- `binding_serializes_seat_and_keeps_live_group_capacity`, `binding_denies_candidate_and_allows_evaluator`, `binding_restores_exact_index_and_worktree` and `binding_excludes_every_material_author_family` drive the native lab CLI, route and evaluator with sealed fixture manifests, including the negative controls above.
- `experiment_budget_holds_unknown_nested_liability` drives payment mediation for simultaneous scopes, replay, crash-before-ack, unknown outcome, authoritative settle and verified expiry. Demonstrate a second payable call refused during the hold and exactly one charge after replay. Include unbounded liability and unknown settlement controls.
- `step_zero_requires_four_separate_reviewed_bindings` drives the Step 0 CLI and rejects absent, reused, wrong-revision and unreviewed records, a mutated evidence file and unsafe arm provenance. Verify authorized synthetic dry cases never call a paid provider. The receipt/runner contracts and CLI do not exist on main.

## Non-goals

Campaign scheduling, spending approval, a new gateway, production experiment promotion, or selecting the owner's first paid claim and margins.

## Acceptance

Run the card check from the repository root. All named cases must run and pass.

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test experiment_admission && cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test experiment_step_zero`

The sibling card and tree name the complete write set and test targets. Use synthetic fixtures. A private evidence bundle stays outside the checkout and is supplied by argument. Attach a redacted summary with revisions, counts and outcomes.

Ship with: none (independent binding review and purchase authorization precede any paid use)
