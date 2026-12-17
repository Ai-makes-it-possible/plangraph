# SKILL-SCIENTIFIC-MODEL-BUILDING

- plan_source: Accepted pipeline plan v1.1, §5 F8, §§7 and 12; MAP2 F8, keeper done criteria, R5 §3 and plan review r1–r3.
- base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main after F1; F1 orders delivery only).
- card SHA-256: b197b8ff0ad3a99e0fb0a6566d4d28693e5650daed75085a2e3727397653b9c8
- tree SHA-256: c86c73997cf9ae693eb808436f8a29d7cbd201f4b387bfcf15155ac5d280991f
- evidence_after_deploy: Documentation delivery only; attach the two observed failure classifications and the both-pass control from the repository check.

## Objective

Make the scientific-model skill demonstrate independent failure of calibration and empirical fit with fixed synthetic fixtures.

## Decision sources

R5 §3 is borne out by `skills/scientific-model-building/SKILL.md` and `skills/scientific-model-building/references/tests.md`: simulated-data recovery and predictive validation already exist. Calibration here is inclusion of a known parameter in nominal 90% intervals across a fixed synthetic set of 100 replicates. The fixture accepts 85 through 95 inclusions. Empirical fit is RMSE at most 1 on independent fixed held-out observations, with no refit. Use deterministic synthetic vectors and enforce the two gates independently. These bounds specify the fixture and leave the existing skill's preregistered workload-specific margins in force.

## State and ownership

Test data live in Rust test fixtures with a fixed set of indices, parameters, predictions and observed outcomes. Each test owns its fixtures and produces no persisted model, lock or lease. A failed gate returns its typed reason even when the other gate passes; a missing or invalid vector fails the corresponding check. Running the command repeatedly uses identical inputs.

## Call paths

The two skill cross-references direct the reader to `cargo test --manifest-path rust/Cargo.toml -p pg-policy --test scientific_model_fixtures`. The checked-in skill evals describe what a consumer must report. Keep the current index and existing skill checks.

## Reuse

Extend the simulator recovery, empirical observation-model and held-out verification sections of the same skill and its test reference. Follow the skill's existing split and baseline guidance. Implement the fixture calculations inside the Rust test target.

## Tests

- `calibration_fails_despite_empirical_fit` drives the Rust target with 60/100 inclusions and RMSE below 1, reporting only the calibration failure.
- `empirical_fit_fails_despite_calibration` drives it with 90/100 inclusions and RMSE above 1, reporting only the fit failure.
- `both_checks_pass_for_the_sealed_control` requires both passes for 90/100 inclusions and RMSE below 1 and rejects malformed or missing vectors. The target is absent on main. Preserve the existing skill eval cases and run the existing skill checks.

## Non-goals

Experiment ranking, fitting or freezing an actual model, a general model runtime, or a new dashboard.

## Acceptance

Run the card check from the repository root. All named cases must run and pass.

`cargo test --manifest-path rust/Cargo.toml -p pg-policy --test scientific_model_fixtures`

The sibling card and tree name the complete write set and test targets. Use synthetic fixtures. A private evidence bundle stays outside the checkout and is supplied by argument. Attach a redacted summary with revisions, counts and outcomes.

Ship with: SKILL-PROFILE-FIRST-FAST-AND-STILL-CORRECT (same post-F1 base, independent Rust test targets and one skill-fixture PR)
