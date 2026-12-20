# CODEX-AGY-ACP-SPIKE-D6310

plan_source: supplied keeper digest, router rules 3.53 and 3.62, and D-7226
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: 600f7e715dc37cad1fb39ad7333841ab3a9c75e74f6b7846b0551157866d3974
tree SHA-256: 891bf623d60edde4f8143c1471310c9374a3da737613c8c8f37f1263ea04dab2
evidence_after_deploy: Record one authorized synthetic run per transport candidate and attach the sanitized decision rows in the keeper.

## Objective

Measure whether agy through OmniRoute ACP and each Codex transport can run a tiny native task with verifiable model, quota attribution, steering and stream completion.

## Decision sources

Router rules 3.53(3) (D-6310) and 3.62 (D-6482) require the native harness and recorded harness identity. Apply the central gateway decision D-7226 to agy. The spawner tool description calls the gateway ACP (`rust/pg-spawnd/src/tools_list.json:49`), which is a description and supplies no evidence about the transport a run used. Inspect the installed versions and initialize each endpoint before claiming availability. The spike compares an ACP adapter with Codex app-server and measures agy via the configured OmniRoute ACP connection.

## State and ownership

The probe owns one isolated scratch directory and one session per candidate. Use synthetic text and a fixed requested model per harness. Use the existing authorized account for that harness. Capture only sanitized event kinds, timings, model identity, opaque quota attribution and terminal disposition. Stop the probe child on timeout, close its pipes and mark the result inconclusive when either served identity or attribution cannot be verified.

## Call paths

Drive initialize, session creation, stream and steer during a tiny response, then verify one terminal event. Use two fixed markers, one initial and one supplied by steering, and record whether the final response observed the second. Bound each candidate to one task and the configured probe timeout. Compare streamed served identity with the gateway or native accounting witness, and record session and transport versions. Record unsupported capability, authentication refusal, quota limit and transport failure independently. Choose one eligible transport per harness. For Codex, prefer the candidate that passes all checks and supports the required steering natively, then the one with lower measured completion time if both do. A candidate that cannot prove the required behavior stays ineligible. Report the refusal or missing installation in the keeper if no candidate qualifies.

## Reuse

Use the existing served-model event parsing in `rust/worker-core/src/events/agy.rs` and the route and quota identity from the configured harness, as described in `docs/SPAWNER.md:439`. Keep the temporary Rust probe and its fixtures out of production routing.

## Tests

The Rust probe fixture covers incremental frames, a failed or mismatched initialize, early EOF, a steer acknowledgment without a corresponding response, terminal error, and a served-model or quota mismatch. The positive transcript proves both markers and one terminal result.

## Non-goals

Production adapter integration and fallback routing belong to follow-up keeper items. The spike produces keeper evidence and follow-up definitions.

## Acceptance

Attach one result per candidate to the keeper with initialization, first-event and completion times, served model, opaque quota bucket, steering result and terminal event count. Attach the parser fixture result if a Rust probe was needed. Define the implementation item for each eligible selection, or record the specific missing proof and leave that harness undecided. Run the card check with ACP_PROBE_EVIDENCE set to the sanitized JSON attachment. Its runs carry candidate, disposition, model, quota attribution, timings and steering observations. Its decisions map records the selected candidate or the unresolved reason for each harness.
