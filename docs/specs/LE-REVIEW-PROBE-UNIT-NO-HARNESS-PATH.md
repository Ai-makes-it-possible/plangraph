# LE-REVIEW-PROBE-UNIT-NO-HARNESS-PATH

- plan_source. Supplied sb12-1102 digest for plangraph:LE-REVIEW-PROBE-UNIT-NO-HARNESS-PATH, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections 5386f609c8b0af89946be745d018dabb40a1e0de67d2ee80d6e73bdd4d6a6790.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 2c8d3a8a82980ceac39c41708c7967d8e7099543c151e34e85ef01e96648b666
- tree SHA-256. 3442ca7421177a9051444f99f0e5323ec8cbfb3c8fe049e71149a048ec5fbd0c
- evidence_after_deploy. On the designated probe host, capture a systemd service pass with real per-leg results and no harness-missing entries.

## Objective

Guard all systemd harness entry points against regressing the landed user-manager PATH resolution.

## Decision sources

Apply the item's D-6658, D-6659, D-6688, D-6689, D-6709, D-6713 and D-6714 constraints. The Rust tests in `rust/pg-spawnd/tests/review_probe_path.rs` already exercise scheduled probe resolution, the Codex launch and exit 3 with no state when every harness is absent. The remaining incident requirement is inventory coverage of direct and indirect unit entry points.

## State and ownership

This is a regression guard and documentation change. The unit file and consumer checked into the repository determine which launch path is examined. The guard runs with a fixture home and bare manager PATH.

## Call paths

- E1. In the Rust probe-path target, discover every tracked service under deploy/systemd with a NUL-delimited Git listing. Compare discovered file paths and their Exec directive signatures against a reviewed inventory. Every tracked service must have a classified entry, even for no harness, and every entry must still match a tracked service. Scan all Exec phases, handle systemd execution prefixes and command wrappers, and leave unknown delegated launchers unclassified so the test fails. A positive classification requires either an explicit executable path with a reviewed expansion or the shared resolver proven using the bare manager PATH fixture. The direct Claude daemon is an explicit-path control and the fleet lifecycle unit is a pg-spawnd entry with source-classified delegation. Keep the scheduled review probe's real launcher control. If the auth-fallthrough item changes its unit command first, inventory the new Rust wrapper and follow it to the same probe.

## Reuse

Reuse `rust/pg-spawnd/tests/review_probe_path.rs::service_argv`, `manager_python` and the existing fixture probe. Preserve the probe’s infrastructure exit and no-state contract. The older unit PATH defect already has the functional fix on main. The resolver is `src/plangraph/routing_support/clients.py::resolve_harness_client`.

## Tests

- X1. E1, changed. cargo target review_probe_path::systemd_harness_launch_inventory_enforces_path_resolution. Asserts B1's observable outcome. File `rust/pg-spawnd/tests/review_probe_path.rs` (changed). Launch the guard on the tracked inventory and on a disposable Git fixture. A newly tracked service absent from the inventory fails even when it launches a harmless executable. A known service changed to an unresolved bare harness also fails. Cover stale inventory entries and changed Exec signatures, and retain the explicit-path and resolver success controls.

## Non-goals

Keep the landed probe and resolver implementation and leave timer changes to the attended operator.

## Open questions

- Q1. Where should the closed inventory live? A. In the existing Rust test with rationale for each indirect launcher. B. In an adjacent fixture manifest consumed by that test. Default A. Either representation must reconcile exhaustively against tracked services and parsed Exec directives.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Every tracked service is classified, and an unknown service or unresolved harness path fails the guard. | X1 |
| I1 | E1 | The operator can inspect the recorded check against the deployed contract. | judged: deployment evidence / On the designated probe host, capture a systemd service pass with real per-leg results and no harness-missing entries. / Save the run or observed interval receipt with the item. |

Run the card's exact named checks and require each target to report one passing test per invocation. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry.

Use the scoped documentation fragments listed in the card. For any other mapped page already near or over its budget, replace the relevant prose in place within its verified budget. Keep shared documentation edits out of parallel implementation branches.
