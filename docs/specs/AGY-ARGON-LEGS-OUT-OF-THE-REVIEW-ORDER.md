# AGY-ARGON-LEGS-OUT-OF-THE-REVIEW-ORDER

- plan_source. Supplied keeper contract, as recorded in this item's reviewed batch draft. SHA-256 c01951d34746b4a32149c7990e26aaa177edfddb2b21a99c5ca4cbce18d27899
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. f20a7f1a09a6c25eb8123d673e2b2a250a958d2653697380f6a8c21449e5e2ea
- tree SHA-256. 28af0a3b97de61a55e4417e7370e2fbdec406679dddc8dd5f3a11d2a1f6430a9
- evidence_after_deploy. Retain a redacted controller result from the installed review probe plus the admitted agy model roster and revision used to compare it.

## Objective

Serve the planner and all-reviewers probe from one Rust review order that omits retired Argon legs.

## Decision sources

D-7207 requires a Keeper dependency for the Rust prerequisite, proposed as `plangraph:AGY-REVIEW-ROUTING-RUST-PORT`. The supplied contract has no assigned key. Routing must create or bind it and add the dependency edge before dispatch. It takes ownership of the Python planner, catalog and probe seams before this item can dispatch. The edits at `src/plangraph/planner/seats.py:16`, `src/plangraph/planner/routing.py:428` and `src/plangraph/planner/legs.py:269` cannot be implemented with deletions and one replacement call. This card uses the Rust port option. The prerequisite must provide the Rust consumer seams and remove the replaced Python behavior using whole deletions and any separately authorized compatibility call. Do not assume the D-7358 valve.

## State and ownership

Move the full ordered roster from `src/plangraph/planner/legs.py:269` to the existing Rust owner in `rust/worker-core/src/review_split.rs`. Keep one ordered table, with model, harness, fallback and native-CLI capability on each applicable row. Drop the two Argon rows and carry the remaining relative order and substitutions across exactly. `rust/pg-spawnd/src/review_route.rs::eligible` uses the shared capability projection instead of maintaining an independent model list. The required-slot definitions in `rust/worker-core/src/review_part_acceptance.rs::REQUIRED_LEGS` continue to own slot and family identity.

## Call paths

Planner and catalog consumers read the static roster through the prerequisite's Rust seam. The Rust review probe reads the same roster and intersects its agy rows with the installed CLI's `agy models` output obtained once per probe run. A successful empty listing yields no agy candidates. A failed command or malformed result marks agy unavailable with a reason, makes zero agy probe calls and leaves non-agy probes running. The static roster and catalog loading never query availability. `deploy/systemd/plangraph-review-probe.service:11` currently starts the legacy probe, so the prerequisite must include its cutover and contract.

## Reuse

Reuse the canonical required seat substitutions and the retired-model guard in `rust/worker-core/src/review_split.rs::retired_argon_review`. The prior `REVIEW_ORDER`, `REVIEW_FALLBACK_LEGS` and Argon score aliases become removed code in the coordinated port. Audit the Python behavior through `src/plangraph/spawner/cli.py:411`, `src/plangraph/routing_support/catalog_seed.py:12` and `src/plangraph/planner/seats.py::smart_review_legs` before cutover.

## Entry points

- E1. Rust planner and installed review probe candidate selection.
- E2. Probe startup and static roster loading with unavailable agy inventory.
- E3. Native review and smart-alternate admission.

## Tests

The entry marker `changed` identifies an acceptance change in the spec renderer. The tree labels the corresponding test implementation as new.

- X1. E1, changed. cargo target review_order::review_order_drives_planner_and_probe. Asserts B1's observable result. File `rust/plangraph-cli/tests/review_order.rs`.

- X2. E2, changed. cargo target review_order::review_order_handles_unavailable_agy_roster. Asserts B2's observable result. File `rust/plangraph-cli/tests/review_order.rs`.

- X3. E3, changed. cargo target review_order::review_order_preserves_supported_policy. Asserts B3's observable result. File `rust/plangraph-cli/tests/review_order.rs`.

## Non-goals

The prerequisite owns compatibility and deployment rewiring. In this card, delete the complete obsolete tests that require Argon at `tests/test_gemini_flash_retired.py:117` and `tests/test_route_policy_review_choice.py:448`, after X1 and X3 preserve their supported behavior. Those assertions deliberately change. Preserve all other test functions in those files. Keep installed-route policy holds, historical quota grouping and non-review model behavior. Historical benchmark, prompt and quota fixtures that never assert current candidate admission stay covered and may retain Argon IDs.

## Acceptance

Require all three Rust tests and the prerequisite's vetted call-path inventory before dispatch. On the approved controller run, compare the installed probe's agy set with the roster intersection after existing holds. Record the missing-roster behavior and the unchanged non-agy projection separately.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Run the Rust planner and probe projection with one fixture roster and assert the full non-agy order, the exact agy intersection and the required substitutions. | X1 |
| B2 | E2 | Pass a failed listing, malformed output and a valid empty inventory. Check zero agy launch calls, explicit unavailability for failures, unchanged non-agy probes and unchanged static catalog load. | X2 |
| B3 | E3 | Exercise the supported smart alternates, family exclusions, quota holds and planner/probe production seams after the prerequisite. Cover Hydrogen in the review route, paid ordering, unaffected writer order and Flash exclusion from the first deleted test. Cover Muse alongside the smart seat, fallback after an empty verdict, missing Muse, and the detached handshake from the second deleted test. A retired candidate never launches. | X3 |

Run the card's `check_cmd` from the repository root. Every named test must report its own passing result. A missing, filtered or ignored test fails the command.

## Questions

The driver must bind the proposed prerequisite key to the actual Keeper item, its Rust consumers, scoped Python deletions and native probe-unit cutover before dispatch. Default. Land the planner, catalog and probe Rust seams first. Option. Use a separately approved consolidated Rust port and rebind the implementation card. Either choice preserves the one authoritative Rust roster and the inventory failure contract.
