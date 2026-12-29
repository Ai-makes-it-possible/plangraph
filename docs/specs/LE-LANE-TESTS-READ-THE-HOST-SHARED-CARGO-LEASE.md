# LE-LANE-TESTS-READ-THE-HOST-SHARED-CARGO-LEASE

- plan_source. Supplied item plangraph:LE-LANE-TESTS-READ-THE-HOST-SHARED-CARGO-LEASE, priority 8, review tier high. SHA-256 1099fa4fc5be96059a41310d881da2f036f372a85de0dcfdb1eae24f28d2f80d of the item block in the supplied brief.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. 54fbd56f531d2b5f20f2cfdbfaf953d246abdd3eb1a8e81cd9eabc263fae82f8
- tree SHA-256. 9e6ece4bcf68c81672e673a15b0b578131368bf5f8d34d14a39af10f925a817c
- evidence_after_deploy. Retain the policy output for the planted violation and the passing fixture. No deployment step is required.

## Objective

The test-source policy refuses explicit paths into the user's default Cargo lease while allowing fixture-owned targets.

## Decision sources

`442d0046c` isolates the two reported probe cases through `test_cargo_data_drive_target.py::isolated_cargo_lease_target`. The function-scoped `conftest.py::isolated_build_cache` already gives pytest a private target. The remaining first slice catches direct attempts to bypass fixture placement by constructing the default lease path from the user's home in test source.

## State and ownership

Extend `pg-policy --test-sources` to flag a direct join from Python `Path.home()` or Rust `std::env::home_dir()` to `.cache/plangraph/cargo-target` or its adjacent `cargo-target.plangraph-lock`. Flag Python `expanduser` on the same tilde-prefixed paths. Check Python test modules and Rust test expressions, including embedded Python executed by Rust tests. Report the relative file and source line. Inert strings and joins rooted in a temporary path are valid. The scan uses source text only.

## Call paths

- E1. `rust/pg-policy/src/main.rs` routes `--test-sources` to `test_sources.rs::check` and `scan`; extend that single tree walk.

## Reuse

Reuse the existing Tree-sitter Python walk, the Rust `syn` visitor and embedded Python inspection in `test_sources.rs`. Derive the path forms from the target and adjacent lock contract in `cargo_cache.rs::lease_lock_path` and `host_ready.py::cargo_lease`. Use the existing synthetic roots from the integration tests.

## Tests

- X1. E1, changed. cargo target test_sources::rejects_home_only_environment_patches. Asserts B1's observable result for Python test files and embedded fixture code, with fixture-owned roots and inert examples as controls.
- X2. E1, changed. cargo target test_sources::rejects_raw_lf_split_and_host_home_with_locations. Asserts B1's observable result for Rust test expressions and keeps the existing checks.
- X3. E1, preserved. cargo target test_sources::repository_test_sources_are_portable. Asserts B1's observable result for the full repository scan.

## Non-goals

Proposed follow-up LE-TESTS-REJECT-HOST-CARGO-LEASE-AT-RUNTIME covers resolution through helpers, config or environment mutation. Keep the existing Python fixture and probe cases in place.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Direct expanded default paths fail with file and line. Identical suffixes under temporary roots and inert examples pass. The existing tree remains green. | X1, X2, X3 |

Run the card’s exact selections on the extended tests before and after implementation.

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None.
