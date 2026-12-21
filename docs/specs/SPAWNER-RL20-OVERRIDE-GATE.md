# SPAWNER-RL20-OVERRIDE-GATE

- plan_source. sb1 item contract from the attended batch order, D-3676, D-3947 and reliability design rev 3.10 sections 4.3, 7.1 and 7.2. SHA-256 aa90d1ce1cecf0eb9522bf918e9479fd8fd1de4181feed92f0e970da4247b416
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 5bc1fb1649a5e4a05f5d31e69057ca37e9843259c4d77d646491ed81973c80cc
- tree SHA-256. 7112247fc46332483374d01a236c7b3d2d2e219423082e332ff42ee723d27a53
- evidence_after_deploy. Record one shadow would_refuse and one unknown-state pass, then obtain router GO on the reviewed SHA before activation.

## Objective

Record and gate every named-leg launch using the selected leg's role-scoped health.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWNER-RL20-OVERRIDE-GATE — Record and gate every named-leg launch using the selected leg's role-scoped health. D-3676, D-3947 and reliability design rev 3.10 sections 4.3, 7.1 and 7.2

The inspected design is `spawner-reliability-design.md`, rev 3.10 in the November 2 proposal directory of the decision repository. SHA-256 2f0745848f2581e59d3142349d034e8316de9f05d5003f58bc6fd7671aa3d486.

- D1. Capture explicit leg intent before normalization in `rust/pg-spawnd/src/leg_ref.rs::admit_ref`. The admitted canonical leg remains selected (D-3947). A combo, planner selection or fallback is not a named-leg override.
- D2. Use the RL18 role-scoped fold and its evidence and bounded reset. OPEN with a future `until` refuses only in `on`; the expired reset is HALF_OPEN, flagged and eligible for RL21. CLOSED and DEGRADED pass. Missing or unusable health yields `unknown` and admits. See `rust/worker-core/src/health_until.rs::fold_with_provider`.
- D3. Ship `off`, validate `shadow` first and record `would_refuse` for OPEN in shadow. In `on`, write one refused run record with `override: true`, `gate_result: refuse` and sanitized evidence and policy-eligible alternatives. An admitted explicit leg records `pass`, `half_open` or `unknown`; automatic launches record `override: false`. Use `rust/pg-spawnd/src/spawn.rs::save` and `rust/pg-spawnd/src/runs.rs::Runs::start_prepared`.

## State and ownership

The admission decision belongs to the daemon and is computed immediately before scheduling. Carry one audit result into the run record and its receipt, including the health class, evidence references and reset when present. The refused branch allocates no launch slot. Dry run computes the same decision without starting a process. Persist the audit with the owner's existing record write so a restart does not regenerate a result from new health data.

## Call paths

- E1. `rust/pg-spawnd/src/spawn.rs::spawn` admits at the RPC door after leg resolution and review-family checks, before `Runs::spawn` or a checkout/native early return can bypass the gate.
- E2. `rust/pg-spawnd/src/run_query_cli.rs::spawn` and `rust/pg-spawnd/src/placement.rs::native_spawn` forward named-leg intent to the same admitted path. An explicit leg refusal ends the named request.

## Reuse

- R1. Use `rust/pg-spawnd/src/evidence.rs::EvidenceStore::window`, `rust/worker-core/src/health_until.rs::fold_with_provider` and the report's evidence mapping in `rust/pg-spawnd/src/health_report.rs`. Follow `rust/pg-spawnd/src/leg_ref.rs::configured_mode` for switch precedence.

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
| B2 | E2 | HALF_OPEN and unknown launch the admitted explicit leg; automatic route is marked non-override. | X2 |
| I3 | E1 | The HIGH slice passes fmt, clippy with warnings denied and tests, with two distinct non-writer review families and the judge (D-1442). | judged: release evidence / reviewed SHA passes CI and router authorizes activation explicitly / CI receipts, ACCEPTs and GO |
