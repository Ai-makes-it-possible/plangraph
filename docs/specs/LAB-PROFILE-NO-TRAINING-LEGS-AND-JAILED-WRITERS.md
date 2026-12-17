# LAB-PROFILE-NO-TRAINING-LEGS-AND-JAILED-WRITERS

- plan_source: Accepted pipeline plan v1.1, §5 F2, §§7 and 12; MAP2 F2, keeper done criteria, D2a, D2b, frozen R1.1/C1 and plan review r1–r4.
- base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (common F2/F6 base after CLAIM-IS-CONDITIONAL-ON-THE-APPROVED-SPEC-REVISION, LE-NATIVE-PUSH-CARGO-TRIM-HANDOFF and PIPELINE-LEGACY-REVIEW-LAUNCH; stack on the last integrated predecessor head if unlanded under D-7251. Paid activation additionally requires the G0/G2b hooks).
- card SHA-256: 06d07687630dc0768f8c2794d33224dbedfe96f6d892e49560bb1ba54b2accca
- tree SHA-256: a1d344f17f01d34eb82216b29600401ea0640b2abb41f639a67617480719b12e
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

The shared Rust `experiment_admission` runner owns an append-only versioned campaign ledger under its existing private state root and a single locked atomic reservation transaction per campaign. Reserve integer minor-currency maximums and declared token/resource caps against attempt, wave and campaign together before the first or any nested payable call. Include cancellation latency and non-token charges. Attempt elapsed time starts at admission and includes waits. Take the idempotency key from the attempt/frozen stage/logical call; provider transport retries reuse that key and receipt. Shared setup and outer review have preregistered ownership, allocated once. An unknown-cost result retains the reservation and stops further payable calls for the same attempt. An authoritative settlement verified against that receipt or independently verified provider expiry releases only demonstrably unused amounts. Expiry with no proof keeps the hold. A breach records terminal stop; only unused scopes and the already closed process-group slot release. Crashes recover from durable records and resolve ambiguity before retry. Dry runs neither reserve nor start a model call.

## Call paths

Run `pg-spawnd lab step-zero --bundle DIR` on synthetic no-charge fixtures first. E09 route preview computes eligibility with no reservation. E10 carries the runner-authenticated attempt identity and policy pin in the prepared launch. E11 acquires or validates the reservation immediately before `Runs::start_prepared` starts the supervisor (`rust/pg-spawnd/src/runs.rs:333`). E12 fallback and E16 split retries must enter that boundary for every child (`rust/pg-spawnd/src/review_part_launch.rs:53`). E13 in-process retry/advance reserves before its own spawn (`rust/pg-spawnd/src/review_retry.rs:415`). E18 native review preview remains read-only (`rust/pg-spawnd/src/native_writer_review_route.rs:22`). E23 native writer cold and resumed launches validate the attempt and broker binding before the child starts (`rust/pg-spawnd/src/native_writer_session.rs:101`). Never hand a held attempt to another carrier or fallback. PG-B04 uses validated B05/B10 evidence through existing reviewed policy hooks and confers no ordinary review credit. Host paths missing admission refuse paid lab work.

The lab's external client uses a dedicated home today (`rust/pg-spawnd/src/native_writer_lab.rs:64`). Give each admitted client only a scoped local broker capability. The qualified confined host profile strips direct provider credentials and disallows other payable egress. The trusted broker holds the configured gateway's upstream access. Refuse a client before spawn if it needs its own payable account, bypasses the broker or cannot prove effective containment.

Every logical provider call, nested tool request, paid review or setup call must present the attempt capability and call ID to the broker. The broker derives scope and maximum liability from the protected authorization and returns a versioned reservation with reservation ID, policy and manifest digests, attempt, wave, campaign, stage and call IDs, provider and account scope, currency, maximum minor units and expiry. Send one provider idempotency key per reservation. A broker-side verifier reads authenticated billing and request status from the configured provider or gateway using the broker's service identity. Versioned receipts bind reservation ID, provider and account, provider request and receipt IDs, amount in integer minor units with currency, terminal status (`settled` or `verified_expired`), observed timestamp, evidence digest and authenticated issuer. Verify exact binding and issuer, deduplicate receipts and require explicit no-further-liability evidence before expiry releases funds. Tick time and child-reported usage cannot settle a hold.

The trusted evaluator runs under separate access and replaces the current exit-only result (`rust/pg-spawnd/src/native_writer_lab.rs:220`) with one sealed adapter-v2 result per arm. The runner captures raw evaluator output before parsing and publishes version, baseline/evaluator/manifest and artifact digests, attempt and arm IDs, workload and units, observations, exit/classification, raw-output digest, and runner-owned changed paths/mutation verdict and diff stats. Missing, malformed or failed evaluator output is `evaluator_failed` with evidence, never measured degradation. Send the exact sealed artifact and evidence digest to the independent artifact review. The paired A/A is `repeatable_control` within the frozen tolerance, the planted shortcut is `integrity_rejected`, the degraded candidate is `measured_degradation`, and the evaluator failure is `evaluator_failed`. Add separate candidate denied-read/write and evaluator-positive checks. All cases traverse artifact-to-review under the frozen Step 0 baseline (D2a EXP-12, line 20). C1 approval is for the method. Live selection, budget and margin are owner question 6.4 and need independent binding review under plan §9.

## Reuse

Reuse `native_writer_lab.rs`, `seat_admission.rs`, `reconcile_slots.rs`, `writer_salvage.rs`, common canonical author attribution and the ordinary review/GO policy at the established hook. Use private atomic publication from `run/record_io.rs`. Preserve existing lab allowlist, isolation and direct fixture-denial tests. Use the existing G0/G2b hooks for protected authorization and credit checks before enabling a paid path. The no-charge synthetic path runs on the common F2/F6 base. Existing gate policy changes carry `Gate-Edit: D-7247`.

## Tests

- `held_lab_attempt_never_starts_another_provider_call` drives the supervisor ordinary start, fallback, split retry, E13 retry, native cold and resume doors with a recording fake gateway. A first unknown result holds liability across restart. The attempted second call makes zero provider requests. Wrong-issuer, wrong-scope and unverifiable expiry receipts preserve the hold, and a valid settle permits exactly one subsequent call.
- `lab_refuses_unmediated_client_before_spawn` tries an external client with direct credentials, rebinding and unsupported egress control, observes zero child starts and provider calls, then checks broker-only admission with a fake provider.
- `step_zero_seals_and_reviews_distinct_control_results` drives A/A, shortcut, degraded and evaluator-failure fixtures through real lab evaluator and independent artifact-review admission, observes the four declared classifications, and refuses swapped output or artifact digests.

- `binding_serializes_seat_and_keeps_live_group_capacity`, `binding_denies_candidate_and_allows_evaluator`, `binding_restores_exact_index_and_worktree` and `binding_excludes_every_material_author_family` drive the native lab CLI, route and evaluator with sealed fixture manifests, including the negative controls above.
- `experiment_budget_holds_unknown_nested_liability` drives payment mediation for simultaneous scopes, replay, crash-before-ack, unknown outcome, authoritative settle and verified expiry. Demonstrate a second payable call refused during the hold and exactly one charge after replay. Include unbounded liability and unknown settlement controls.
- `step_zero_requires_four_separate_reviewed_bindings` drives the Step 0 CLI and rejects absent, reused, wrong-revision and unreviewed records, a mutated evidence file and unsafe arm provenance. Verify authorized synthetic dry cases never call a paid provider. The receipt/runner contracts and CLI do not exist on main.

## Non-goals

Campaign scheduling, spending approval, a new gateway, production experiment promotion, or selecting the owner's first paid claim and margins.

## Acceptance

Run the card check from the repository root. All named cases must run and pass.

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test experiment_admission && cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test experiment_step_zero && cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test role_sandbox`

The sibling card and tree name the complete write set and test targets. Use synthetic fixtures. A private evidence bundle stays outside the checkout and is supplied by argument. Attach a redacted summary with revisions, counts and outcomes.

Ship with: AGENT-JAIL (common base and sandbox boundary; merge the no-charge work together and require both denial suites before paid use, plus the separate binding review and owner spending authorization)
