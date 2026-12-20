# DEPLOY-MANIFEST-COVERAGE

plan_source: supplied keeper digest, pr2 replan slice, D-6892 and D-6897
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: b76d87c64d62af3d00da2c6e0568b7d4b4f6133c904c5b49e738ac809f49a03a
tree SHA-256: 4d7b72aca71dedb034d938fb13338ed745108ba5923c5e61a8817f952ed6898d
evidence_after_deploy: Use a merge-group fixture to show affected Rust CI runs and enforces the existing coverage gate.

## Objective

Make existing deployment-manifest coverage run in affected CI for every input that can add or remove a unit or binary.

## Decision sources

The original single-table implementation is present on the base. `deploy/manifest.toml` carries unit roles, env files, first run and role-specific install paths. `rust/plangraph-cli/src/deploy_manifest/scan.rs::unit_files` uses tracked deploy files and recognizes service, timer, socket, target, mount and path, including supported templates. `scan.rs::bin_targets` uses workspace metadata. `rust/plangraph-cli/tests/deploy_manifest.rs::deploy_manifest_names_every_unit_file_and_binary_target` checks both directions. Keep those functions and their explicit exclusion handling. D-6892 and D-6897 refer to earlier landings. `rust/plangraph-cli/src/ci_select/inputs.rs::contains` already recognizes all deployed unit extensions, and `selection.rs::packages` takes the workspace suite for matching deploy paths. A package-local Cargo or binary source change can instead narrow the package list to the changed crate and its reverse dependencies. The manifest checker lives in `plangraph-cli`, which need not be in that graph. Confirm the unit controls and cover that package-local gap.

## State and ownership

Git's changed paths and the candidate's existing deploy manifest are the inputs. The protected CI selector owns test-package selection. The manifest checker reads the candidate and fails for missing or stale rows and invalid consumer or env paths. It performs no host actions.

## Call paths

In the Rust selector, preserve the existing workspace suite for deploy unit changes. Extend `ci_select/selection.rs::packages` so a narrowed package list also schedules `plangraph-cli` when a workspace package manifest or auto-discovered binary path changes. Check old and new names for rename and deletion, use the existing workspace package discovery and include removed targets from the base when candidate discovery alone cannot see them. Preserve the current full-workspace fallback for an unavailable package graph and the existing selection for unrelated edits.

## Reuse

Retain the single unit predicate `deploy_manifest::scan::is_unit_name` used by both the manifest checker and selector. Preserve the deployment tests and the Rust selector's policy fixtures. Use existing exclusions with explicit reasons. The Python fallback remains subject to D-7207. Land or verify the Rust selector on the protected base before declaring affected CI coverage.

## Tests

Keep the new nested unit, deletion and rename cases as positive selector controls. Add failing-on-base Rust fixtures for an unlisted explicit binary target from a different crate and an auto-discovered binary addition or removal. They must select the package that owns `--test deploy_manifest`; include an unrelated-path control. Extend the deploy test with a tiny workspace fixture for a missing target and stale binary entry. Keep the existing six-type tracked-unit fixture and manifest consumer checks.

## Non-goals

Host state, service activation, new manifest format and restoration of superseded Python selector logic.

## Acceptance

Run the card's Rust selector and deploy-manifest tests. The merge-group affected job must select and run the checker on a fixture that introduces an unlisted unit or bin, and the checker must reject the fixture until coverage is declared.
