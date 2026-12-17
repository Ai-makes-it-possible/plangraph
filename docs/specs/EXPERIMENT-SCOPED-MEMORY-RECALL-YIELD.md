# EXPERIMENT-SCOPED-MEMORY-RECALL-YIELD

- plan_source: Accepted pipeline plan v1.1, §5 F4, §§7 and 12; MAP2 F4, R4, R6 PG-US-03 and plan review r1–r3.
- base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (common F3/F4 base after F1 and the listed public-memory prerequisites; stack on the last integrated predecessor head if unlanded under D-7251. Payable trial execution additionally waits for F2).
- card SHA-256: 639a2f5d67b9801386ab662d6a2be7f9ca60a5223ff3de917d6d0d747efede4d
- tree SHA-256: b29ffa390839e9ccccdd5749a26fac460927fc3dcddd564430bee4b598092764
- evidence_after_deploy: Attach blinded paired pass counts, recall latency quantiles, attempt cost, adverse cases and the preregistered adopt, drop or inconclusive result.

## Objective

Measure whether scoped pull memory improves verified task completion over a fixed spec-only control.

## Decision sources

R4 §§3 and 7 describe limited recall-use evidence. The existing pull boundary is `rust/pg-spawnd/src/memory_legs.rs::block` and the command producer is `rust/og-memory/src/commands.rs`. Use the rollout's existing memory applicability and project selection. Emit one timing event per actual lookup with role, closed outcome (ok, empty, unavailable, refused), and elapsed milliseconds. Join experiment rows to the existing attempt ID on the runner side. No content, snippet, query, project label, path, provider text or raw error belongs in this telemetry.

Freeze 40 eligible tasks and their exact approved spec bytes, checkout, pinned model and effort, tool allowlist, attempt limits and verifier before the first run. Seed AB/BA ordering, one isolated checkout per arm, and pin one global and one project graph revision for every B attempt. `og-memory brief` currently recalls the scopes independently (`rust/og-memory/src/legs.rs:60`, `commands.rs:247`). Add the explicit `--trial-pins` structured mode to `brief` with project, expected global and project graph commits and source identities. Pass the pins as a versioned JSON input in the launcher-owned private file selected by the flag. Resolve both scopes through the already configured trusted writer-graph transport. Its output carries version, both actual scope revisions and the rendered brief. Refuse before rendering or injecting if either scope differs, changes mid-read, is missing/unavailable, or comes from an unauthorized source. Compare both returned revisions to the enrolled trial manifest again at `memory_legs::block`; normal brief output and nontrial handling retain their existing contract. A uses the spec only, B uses that spec plus the existing scoped pull. Neither arm changes graph state during the trial. A blind verifier records first-attempt acceptance per task. Analyze the first 40 complete pairs within 14 UTC days; failures after admission are observations, while missing receipts remain missing. Report matched differences and paired 95% intervals.

Adopt only if B improves first-attempt acceptance by at least 10 percentage points, the paired interval excludes zero, no B attempt adds confirmed HIGH or reuses revoked guidance, B p95 recall is at most 2 seconds, and paid cost per verified success is at most 5% above A. Drop if complete comparable evidence shows nonpositive benefit, any such harm case, p95 above the limit, or cost overrun. Other outcomes are inconclusive. Use existing acceptance receipts for benefit, blind finding and canonical revocation rows for harm, recall timings for p95 and admitted attempt ledgers including failures/retries for costs. Missing required costs or fewer than 40 pairs by day 14 prevents adoption. Allow only a confined, verified no-charge cohort before F2 is available and the owner authorizes spending. Every payable arm, including control, retries and final verification, uses F2's broker, reviewed bindings and attempt/wave/campaign reservations before its model call. A prior budget alone does not grant admission. The native session currently starts the carrier directly (`rust/pg-spawnd/src/native_writer_session.rs:101`), so exercise that launch with the propagated trial context and enforce F2's broker boundary for payable runs.

## State and ownership

Trial manifests and receipts live in the private evidence bundle. Add `plangraph evidence memory-trial freeze --bundle DIR`: the coordinator captures a sealed `MemoryTrialManifestV1` (trial ID, exact task and approved packet digests, verifier digest, arm assignment/order, checkout, model/effort, deadline, recall source/revision pair and limits) and hands the supervisor one authenticated arm registration per task. The supervisor persists that registration and issues `MemoryTrialAttemptV1` after the actual run, bound to `(manifest_digest, task_id, blinded_arm_id, attempt_id)` plus spec/checkout/model digests, recall observation and reservation/settlement IDs or verified no-charge receipt. Retries preserve task/arm and carry an explicit parent attempt ID. The independently registered blind verifier runs the manifest's acceptance command against the exact attempt artifact and issues `MemoryTrialVerdictV1` with those same join keys, artifact and verifier digests, acceptance and HIGH findings, and canonical ID plus authorized/revoked revision for any obsolete guidance used. Use the current canonical evidence resolver for harm at issuance and verify the receipt against that recorded revision in analysis. F3 in the same PR supplies the canonical authorization operation used during verdict issuance. The verifier obtains its trusted access read-back through the F3 registered interface in-process where available and marks the observation incomplete for adoption when required access evidence is missing. The CLI analyzer validates issuance, exact joins, invocation evidence and duplicate/cross-task substitution before reporting. The verifier sees opaque arm IDs until results are sealed. Timing follows the existing launcher's event ownership. Dry analysis performs no model calls. Exit on failed publication leaves only the previous completed summary.

## Call paths

Instrument the native and general launcher at their existing memory pull, including resume/retry when a lookup actually occurs. Route the general pull through `prompt.rs` and carry trusted context in the prepared launch. In the trial, use F2 admission through the protected broker contract when installed and fail closed for paid trials when unavailable, leaving no direct client path. Persist `memory_trial_read_only` with the authenticated arm and propagate it on fresh launch, retry, reattach and completion for both arms. Refuse an incomplete trial registration. Check the flag in general `runs.rs` completion before `memory_legs::after_run` (`rust/pg-spawnd/src/runs.rs:596`) and in native completion before `submit_memory` (`46e16fc1d:rust/pg-spawnd/src/native_writer_timing.rs:49`). Do not invoke or enqueue submission even if a fixture plants envelopes; the child gets only recall capability in B and neither memory credential in A. The analysis command reads a sealed bundle and returns a typed result. A policy-inapplicable role performs no recall and has no recall event.

## Reuse

Use `memory_legs::block` and existing scoped `og-memory brief` handling. MAP2 identifies public graph transport `583d55b6b` and its native child `46e16fc1d`. When absent from the writer base, take the transport first and the native hook second, using the tree's complete union. Preserve their existing test and docs changes, the public-graph credential boundary and the feature flag. Add telemetry and trial logic only after the pull is present.

## Tests

- `memory_trial_refuses_mixed_or_changed_graph_revisions` invokes both-scope `og-memory brief` through the real launcher boundary. A matching pair reaches model input; changed global, changed project and mixed or missing pairs produce no injected bytes and no admissible B result.
- `memory_trial_completion_never_submits_envelopes` drives completed native and general processes, resume and retry in both arms with planted envelopes and a recording transport. Assert zero submissions or pending writes, with a nontrial submission control.
- `memory_trial_requires_f2_for_each_payable_arm` drives native and general launch with cost-bearing A and B fixtures, including an owner budget without F2, and observes no model process until the F2 gate succeeds. A synthetic no-charge arm remains runnable.
- `memory_trial_rejects_cross_task_attempt_and_verifier_receipts` swaps task, arm, attempt and artifact identities independently across otherwise valid signed fixture rows and expects refusal before scoring.

- `memory_telemetry_contains_role_outcome_and_duration_only` drives actual launcher memory calls via fixture transport for success, empty and outage and checks one event each, no content and no record for the control arm.
- `native_memory_trial_arms_pin_the_same_inputs` drives the native writer prompt fixture and verifies byte-identical spec, tool allowance, checkout and model across arms and only the B arm calling scoped recall.
- `memory_trial_uses_paired_thresholds_and_stops_on_harm` drives the analysis CLI for adopt, drop and inconclusive, missing/duplicate receipts, revoked advice, budget cost and high findings. Main does not produce the telemetry or command.

## Non-goals

Ranked recall, memory writes, extra review seats or a change to standing memory authority.

## Acceptance

Run the card check from the repository root. All named cases must run and pass.

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd memory_legs && cargo test --manifest-path rust/Cargo.toml -p pg-spawnd native_writer && cargo test --manifest-path rust/Cargo.toml -p og-memory --lib && cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test memory_trial && cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test memory_trial_runtime`

The sibling card and tree name the complete write set and test targets. Use synthetic fixtures. A private evidence bundle stays outside the checkout and is supplied by argument. Attach a redacted summary with revisions, counts and outcomes.

Ship with: RESEARCH-GRAPH-SOURCE-CLAIM-LINKS (shared base, evidence CLI and Omnigraph code; the F3 canonical access read-back backs F4 harm verification, with independent adoption decisions)
