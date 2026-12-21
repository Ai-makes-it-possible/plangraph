# SPAWNER-RL20-OVERRIDE-GATE

- plan_source. sb1 item contract from the attended batch order, D-3676, D-3947 and reliability design rev 3.10 sections 4.3, 7.1 and 7.2. SHA-256 aa90d1ce1cecf0eb9522bf918e9479fd8fd1de4181feed92f0e970da4247b416
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 7641033308aba5be3187ad55f2474e5d26085a7006c2f4c2c5234ad05912c00b
- tree SHA-256. 807d1a9c396a97ca5089475f5ec9f7ef4f5dd53622705d363227da9252eaa8af
- evidence_after_deploy. Record one shadow would_refuse and one unknown-state pass, then obtain router GO on the reviewed SHA before activation.

## Objective

Record and gate every named-leg launch using the selected leg's role-scoped health.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWNER-RL20-OVERRIDE-GATE — Record and gate every named-leg launch using the selected leg's role-scoped health. D-3676, D-3947 and reliability design rev 3.10 sections 4.3, 7.1 and 7.2

The inspected design is `spawner-reliability-design.md`, rev 3.10 in the November 2 proposal directory of the decision repository.

Design SHA-256. 2f0745848f2581e59d3142349d034e8316de9f05d5003f58bc6fd7671aa3d486

- D1. Capture selector intent in Rust admission before the mode-dependent normalization in `rust/pg-spawnd/src/leg_ref.rs::admit_ref`. With override_gate shadow or on, call the strict `resolve_leg` helper for named selectors regardless of leg_ref off/warn/on. A named leg or unambiguous model alias that the admitted request binds to one leg uses that canonical leg under D-3947. Reject an unresolvable, ambiguous or role-ineligible named selector instead of passing it through as automatic. Keep the generic model/combo override path distinct and use trusted selector provenance.
- D2. Use the RL18 role-scoped fold and its evidence and bounded reset. OPEN with a future `until` refuses only in `on`; the expired reset is HALF_OPEN, flagged and eligible for RL21. CLOSED and DEGRADED pass. Missing or unusable health yields `unknown` and admits. See `rust/worker-core/src/health_until.rs::fold_with_provider`.
- D3. Read `PLANGRAPH_RELIABILITY_OVERRIDE_GATE` before scalar or per-role `override_gate` in `reliability.json`, using the raw switch lookup planned by RL18a. Missing/invalid is off. Shadow logs `would_refuse`; on saves one refusal with policy-eligible alternatives and evidence. In both modes, a named-leg evaluation records `override: true` and `gate: true`, including when health is unknown. A model/combo override identified by admitted `plan.p_source` records `override: true` even when it names no single leg. Such overrides and off-mode named overrides record `gate: false` and `gate_result: not_applicable` or `off`, respectively. Automatic routing records `override: false`. Preserve the report denominator in `rust/pg-spawnd/src/health_report.rs:77–85` and the legacy override source in `src/plangraph/spawner/service.py:663–673`.

## State and ownership

The admission decision belongs to the daemon and is computed immediately before scheduling. Carry one audit result into the run record and its receipt, including the health class, evidence references and reset when present. The refused branch allocates no launch slot. Dry run computes the same decision without starting a process. Persist the audit with the owner's existing record write so a restart does not regenerate a result from new health data.

## Call paths

- E1. `rust/pg-spawnd/src/spawn.rs::spawn` evaluates the named leg exactly once after strict leg and role resolution and before default, native or checkout dispatch. Normalize aliases without losing caller intent. Follow `rust/pg-spawnd/src/runs.rs::Runs::start_prepared` for durable projection.
- E2. SPAWNER-ORCHESTRATOR-PARITY owns the Rust transport for installed normal, native and checkout launches. The base's `rust/pg-spawnd/src/run_query_cli.rs:243–260` and `rust/pg-spawnd/src/placement.rs::spawn_adapter` still use the compatibility adapter. In RL20 leave those sources read-only. Run the installed binary against the landed parity transport and observe admission, run records and fake launch counts. Missing parity transport blocks activation.

## Reuse

- R1. Use `rust/pg-spawnd/src/evidence.rs::EvidenceStore::window`, `rust/worker-core/src/health_until.rs::fold_with_provider`, RL18a's shared raw switch lookup and the legacy report's gate field. Do not derive a new routing decision after the explicit leg is admitted.

## Documentation

Create the listed one-rule fragments using the exact source path as the pattern. Map `rust/pg-spawnd/src/override_gate.rs` to `docs/spawner-reliability.md`.

Document installed named-leg status and result receipts in `docs/operations/spawner-run-queries.md`, including the override denominator for non-leg model/combo requests and the meaning of `gate` and `gate_result`. Register named-leg audit behavior in `capabilities.toml` against the override section in `docs/spawner-reliability.md`.

## Tests

- X1. E1, changed. cargo target pg-spawnd::spawn::tests::rl20_open_override_audits_shadow_and_refusal. Asserts B1's on refusal, shadow launch and single saved audit in each mode. Test files: `rust/pg-spawnd/src/spawn.rs` (changed).
- X2. E2, changed. cargo target placement_spawn::rl20_installed_named_and_model_overrides_use_owned_admission. Asserts B2's installed CLI and three placement variants, with one Rust admission receipt, no compatibility launch and preserved generic override fields. Test files: `rust/pg-spawnd/tests/placement_spawn.rs` (changed).

- X3. E1, changed. cargo target pg-spawnd::spawn::tests::rl20_resolves_aliases_and_refuses_ineligible_named_legs. Asserts B3's named-leg and model-alias resolution in both off and warn leg-ref modes and zero launches for ambiguous or role-ineligible selectors. Test files: `rust/pg-spawnd/src/spawn.rs` (changed).
- X4. E1, changed. cargo target pg-spawnd::spawn::tests::rl20_named_and_automatic_legs_preserve_selection. Asserts B4's HALF_OPEN, unknown-health, off-mode, model/combo and automatic cases, checking canonical selection and override/gate fields. Test files: `rust/pg-spawnd/src/spawn.rs` (changed).

## Non-goals

- N1. RL21's probe slot owns single-flight. Keep route fallback, provider health and Python policy outside this slice.

## Open questions

- Activation requires all three installed variants in the parity transport. Keep the switch off if any variant still uses the compatibility launcher.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | OPEN saves one evidence-backed refusal with eligible alternatives in on. Shadow keeps the named launch and saves one would_refuse audit. | X1 |
| B2 | E2 | Installed normal, native and checkout launches produce one Rust audit and never start a compatibility launch. A non-leg model/combo override remains counted but ungated. | X2 |
| B3 | E1 | A named leg and its unambiguous model alias resolve to the same canonical identity with leg_ref off or warn. Ambiguous and role-ineligible named selectors refuse before launch. | X3 |
| B4 | E1 | HALF_OPEN and unknown retain the admitted leg and record an evaluated gate. Off mode preserves the named override without evaluation. Generic model/combo overrides remain counted but ungated, and automatic routing records non-override. | X4 |
| I3 | E1 | The HIGH slice passes fmt, clippy with warnings denied and tests, with two distinct non-writer review families and the judge (D-1442). | judged: release evidence / reviewed SHA passes CI and router authorizes activation explicitly / CI receipts, ACCEPTs and GO |
