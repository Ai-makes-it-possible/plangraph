# LE-REVIEW-PROBE-UNIT-NO-HARNESS-PATH

- plan_source. Supplied sb12-1102 digest for plangraph:LE-REVIEW-PROBE-UNIT-NO-HARNESS-PATH, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections 6867dba2068499af05277c23bb25f8c78e20eac9be6c599f06360e0ff589037a.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. a971863b4d0ecdc671d74bd0854679056d9fd6c4868bcf77876e82ca677cbfc5
- tree SHA-256. 0cdea98abb0667b9a1cb3ea62950b9a6241194cd10584768dd03f068ca01c3e7
- evidence_after_deploy. On the designated probe host, capture a systemd service pass with real per-leg results and no harness-missing entries.

## Objective

Guard all systemd harness entry points against regressing the landed user-manager PATH resolution.

## Decision sources

Apply the item's D-6658, D-6659, D-6688, D-6689, D-6709, D-6713 and D-6714 constraints. The Rust tests in `rust/pg-spawnd/tests/review_probe_path.rs` already exercise scheduled probe resolution, the Codex launch and exit 3 with no state when every harness is absent. The remaining incident requirement is inventory coverage of direct and indirect unit entry points.

## State and ownership

This is a regression guard and documentation change. The unit file and consumer checked into the repository determine which launch path is examined. The guard runs with a fixture home and bare manager PATH.

## Call paths

- E1. Extend the existing test target to inventory tracked systemd services and their Exec phases that invoke harnesses or Node CLIs directly or through maintained dispatch. Require an explicit executable path or a launch path exercised with the shared resolver. Cover the direct Claude daemon and the scheduled review probe.

## Reuse

Reuse `rust/pg-spawnd/tests/review_probe_path.rs::service_argv`, `manager_python` and the existing fixture probe. Preserve the probe’s infrastructure exit and no-state contract. The older unit PATH defect already has the functional fix on main. The resolver is `src/plangraph/routing_support/clients.py::resolve_harness_client`.

## Tests

- X1. E1, changed. cargo target review_probe_path::systemd_harness_launch_inventory_enforces_path_resolution. Asserts B1's observable outcome. File `rust/pg-spawnd/tests/review_probe_path.rs` (changed). Enumerate tracked service entry points and resolve each recognized direct or delegated launch mechanism with the fixture. Inject a direct unresolved Node CLI unit and require the diagnostic to name the service.

## Non-goals

Keep the landed probe and resolver implementation and leave timer changes to the attended operator.

## Open questions

- Q1. How should indirect units be declared? A. Checked inventory at the existing Rust test with source evidence, and reject unknown harness dispatch. B. Derive recursively from systemd and maintained executable metadata. Default A.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A service that needs user harness resolution is covered, and a fixture unit with a bare unresolved harness fails the guard. | X1 |
| I1 | E1 | The operator can inspect the recorded check against the deployed contract. | judged: deployment evidence / On the designated probe host, capture a systemd service pass with real per-leg results and no harness-missing entries. / Save the run or observed interval receipt with the item. |

Run the card's exact named checks and require each target to report one passing test per invocation. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry.
