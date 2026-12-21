# SPAWNER-RL20-OVERRIDE-GATE

- plan_source. sb1 item contract from the attended batch order, D-3676, D-3947 and reliability design rev 3.10 sections 4.3, 7.1 and 7.2. SHA-256 aa90d1ce1cecf0eb9522bf918e9479fd8fd1de4181feed92f0e970da4247b416
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 63a5b60cc3e26ac62cca12f0f53ae5b8d356a4995999c235ff9af09efd491c00
- tree SHA-256. 4d22f736cd16255c9f631cd129be02618d6076d41d66e2417e2d490f698ad0e8
- evidence_after_deploy. Record one shadow would_refuse and one unknown-state pass, then obtain router GO on the reviewed SHA before activation.

## Objective

Record and gate every named-leg launch using the selected leg's role-scoped health.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWNER-RL20-OVERRIDE-GATE — Record and gate every named-leg launch using the selected leg's role-scoped health. D-3676, D-3947 and reliability design rev 3.10 sections 4.3, 7.1 and 7.2

The inspected design is `spawner-reliability-design.md`, rev 3.10 in the November 2 proposal directory of the decision repository. SHA-256 2f0745848f2581e59d3142349d034e8316de9f05d5003f58bc6fd7671aa3d486.

- D1. Capture explicit leg intent before normalization in `rust/pg-spawnd/src/leg_ref.rs::admit_ref` and preserve it as typed internal admission data. A canonical bare or qualified leg reference remains selected under D-3947. A combo request, planner selection or fallback is not a named-leg override. Untrusted request fields never supply the internal marker.
- D2. Use the RL18 role-scoped fold and its evidence and bounded reset. OPEN with a future `until` refuses only in `on`; the expired reset is HALF_OPEN, flagged and eligible for RL21. CLOSED and DEGRADED pass. Missing or unusable health yields `unknown` and admits. See `rust/worker-core/src/health_until.rs::fold_with_provider`.
- D3. Read `PLANGRAPH_RELIABILITY_OVERRIDE_GATE` first, then scalar or per-role `override_gate` in `reliability.json`. Reuse RL18a's `leg_ref::switch_value` under its existing invalid/missing-off rules. Off leaves selection alone; shadow records `would_refuse`; on records one refusal with policy-eligible alternatives and evidence. Persist `override`, `gate_result` and legacy boolean `gate` from the same decision: true when evaluated in shadow/on, including inconclusive health, false when bypassed. `health_report.rs:77–85` reads that boolean.

## State and ownership

The admission decision belongs to the daemon and is computed immediately before scheduling. Carry one audit result into the run record and its receipt, including the health class, evidence references and reset when present. The refused branch allocates no launch slot. Dry run computes the same decision without starting a process. Persist the audit with the owner's existing record write so a restart does not regenerate a result from new health data.

## Call paths

- E1. `rust/pg-spawnd/src/spawn.rs::spawn` evaluates the named leg exactly once after strict leg and role resolution and before default, native or checkout dispatch. Normalize aliases without losing caller intent. Follow `rust/pg-spawnd/src/runs.rs::Runs::start_prepared` for durable projection.
- E2. The reviewed base's `run_query_cli.rs:243–260` and `placement.rs::native_spawn` / `checkout_spawn` invoke the Python compatibility launch adapter. First land the Rust request transport from SPAWNER-ORCHESTRATOR-PARITY for all three named-leg paths; forward to the admission in E1 and preserve the canonical leg on the placed worker. Hold activation until no named-leg entry bypasses the gate. An explicit refusal ends that request.

## Reuse

- R1. Use `rust/pg-spawnd/src/evidence.rs::EvidenceStore::window`, `rust/worker-core/src/health_until.rs::fold_with_provider`, RL18a's shared raw switch lookup and the legacy report's gate field. Do not derive a new routing decision after the explicit leg is admitted.

## Documentation

Create the listed one-rule fragments using the exact source path as the pattern. Map `rust/pg-spawnd/src/override_gate.rs` to `docs/spawner-reliability.md`.

Register named-leg audit behavior in `capabilities.toml` against the override section in `docs/spawner-reliability.md`.

## Tests

- X1. E1, changed. cargo target pg-spawnd::spawn::tests::rl20_open_override_audits_shadow_and_refusal. Asserts B1's mode and record checks.
- X2. E2, changed. cargo target pg-spawnd::spawn::tests::rl20_named_and_automatic_legs_preserve_selection. Asserts B2's selection and audit checks.

## Non-goals

- N1. RL21's probe slot owns single-flight. Keep route fallback, provider health and Python policy outside this slice.

## Open questions

- Which production entry owns the audit during CLI cutover? Options are the shared daemon admission or a CLI translation before daemon submission. Default is daemon admission with the CLI forwarding intent.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | OPEN is refused with evidence and alternatives and one saved record in on; shadow launches the named leg and saves would_refuse. | X1 |
| B2 | E2 | Installed normal, native and checkout named-leg launches reach the Rust admission once. HALF_OPEN and unknown retain the admitted leg, and automatic routing records non-override. | X2 |
| I3 | E1 | The HIGH slice passes fmt, clippy with warnings denied and tests, with two distinct non-writer review families and the judge (D-1442). | judged: release evidence / reviewed SHA passes CI and router authorizes activation explicitly / CI receipts, ACCEPTs and GO |
