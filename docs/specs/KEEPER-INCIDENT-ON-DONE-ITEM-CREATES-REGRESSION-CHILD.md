# KEEPER-INCIDENT-ON-DONE-ITEM-CREATES-REGRESSION-CHILD

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:KEEPER-INCIDENT-ON-DONE-ITEM-CREATES-REGRESSION-CHILD` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. e71a67c361b059a6a561443c55c306d4d97f44067b9ff0b63da5543f7ec88917
- tree SHA-256. 74c4670f077613937d96c2d11cc628a77d9681d93a4266efee7b6978f648a976
- evidence_after_deploy. Read back the open child and unchanged done source after an authorized regression report. Record the response key and event sequence.

Implementation follows D-7207. Put new behavior in Rust and retire redundant Python by deletion after its supported callers switch.

## Objective

Record an incident against a done keeper item on a linked open regression item while leaving the original done.

## Decision sources

Use the authenticated role and project checks, evidence URL validation and `incident_appended` event in `src/plangraph/keeper/store_cards.py::CardsMixin.incident`. Branch on the source row's stored lifecycle state inside the mutation. The source is the canonical project item key. Item definitions already expose `design_ref`, `slice_parent` and the `under` gate form in `src/plangraph/keeper/store_create.py::KNOWN_ITEM_FIELDS` and `:349`; resolve the questions below before treating any of these as the inherited reference.

## State and ownership

Within the keeper writer, load source and linked regressions, allocate the next unused positive suffix, and create one open item or append to the existing open regression. Serialize competing writers at the source identity and enforce the same identity on retry. Use normal definition validation, event creation and the existing `corrects` relationship. Store the original key once in `corrects` and expose `regression_of` as its incident-specific API projection. Identify existing regression children by the generated key form and exact `corrects` match. A manually entered correction is independent of the incident series. Commit the child, link and incident details together. Validation failure and a crash before commit leave no partial child or link. Leave state, epoch and event stream of the completed source untouched. Preserve the attribution and optional evidence with the incident.

## Call paths

The Rust CLI sends the existing incident request using the selected keeper profile. `src/plangraph/keeper/api.py:563` also reaches the store incident verb for direct HTTP clients. Bind the Rust verb at the authenticated store seam used by that route, through the Rust server construction hook before the daemon starts its HTTP thread (`src/plangraph/keeper/daemon.py:124,148–165`). Return the actual target as `key`, including when appending to the open regression. A redirected reply identifies the original with regression_of so clients can distinguish it from an unrelated response. Update the strict HTTP reply check in `rust/plangraph-cli/src/ci_watch/keeper/incident.rs::incident` so callers can accept a correctly identified redirected incident.

## Reuse

Keep the store's authorization, write, refusal, definition and event interfaces as the only ones mutating data. See `src/plangraph/keeper/store.py::_run`, `::_write`, `src/plangraph/keeper/store_create.py::CreateMixin` and `src/plangraph/keeper/events.py::fold`. Use the existing native callback machinery in `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/daemon.rs`. `docs/SPEC.md:18` and `src/plangraph/views.py:129–139` define and validate `corrects`; item creation includes it in the ledger (`src/plangraph/keeper/store_create.py:404–410`).

## Tests

Through Rust CLI plus disposable PostgreSQL Keeper, `done_incident_creates_open_linked_regression` asserts returned key, inherited fields, Why and original state. `second_incident_appends_to_open_regression` compares child identities and ordered incidents. `closed_regression_allocates_new_suffix` checks every prior link remains. `concurrent_done_incidents_converge` starts two requests and sees one child and two reports. Test a cancelled source, out-of-project L1 and rejected evidence at the HTTP door.

`incident_preserves_existing_http_refusals` covers a cancelled source, an out-of-project role and rejected evidence.

| ID | Rust test | File | Tree status |
| --- | --- | --- | --- |
| X1 | `done_incident_creates_open_linked_regression` | `rust/plangraph-cli/tests/keeper_incident.rs` | new |
| X2 | `second_incident_appends_to_open_regression` | `rust/plangraph-cli/tests/keeper_incident.rs` | new |
| X3 | `closed_regression_allocates_new_suffix` | `rust/plangraph-cli/tests/keeper_incident.rs` | new |
| X4 | `concurrent_done_incidents_converge` | `rust/plangraph-cli/tests/keeper_incident.rs` | new |
| X5 | `incident_preserves_existing_http_refusals` | `rust/plangraph-cli/tests/keeper_incident.rs` | new |

## Non-goals

Keep incident behavior on live items and the cancelled-item refusal. Keep review evidence, claim, waiver and done state on the source. Gate any deletion of the redundant Python handler on Rust parity for its supported callers.

For mapped documentation, update the existing Store verbs entry or replace one CLI line in `docs/KEEPER.md:186–197,547–553` and put additional detail in `docs/contract/keeper-contract-v1-routes.md`. Keep the shared keeper guide at or below its starting line count (994 at this base), including after combining these specs.

Replace the existing lesson incident bullet at `CONTRIBUTING.md:497–500` in place and put additional examples in the route reference. Keep CONTRIBUTING at or below its starting line count (985 at this base).

## Acceptance

Run the card's Rust command with a disposable PostgreSQL address. Read `show --json` for the source and child and verify that a second response names the same open child. Gate dispatch on answers that affect persisted link or compatibility.

Resolve each `docs-map.d/<...-fragment>.map` placeholder to the filename derived from its exact source path before implementation. The matching tree row supplies the source and destination (`CONTRIBUTING.md:517`).

## Open questions

- Which existing fields represent the inherited spec and parent? Default proposed: use `design_ref` and the original structural parent, preserving its exact kind of relationship. Option: use a resolved spec reference and a separate parent link if those are the keeper authorities.
- Should regressions of answered questions or decisions also mark those answers as superseded? The proposed default reuses `corrects` throughout and exposes `regression_of` for generated regression items. `src/plangraph/views.py::answers` derives supersession from `corrects`. If the owner wants incident reports to preserve an answer's authority, obtain an explicit decision for a distinct typed relationship and update the storage, replay and read scope before dispatch.
- What should a report do when the latest regression is claimed or in review? Default proposed: append to that active child. Option: allocate a new child once the active child's state differs from `open`.
- When should the existing fallback incident body retire? The proposed default retains it until the supported-runtime cutover covers direct-store consumers. The other option makes that cutover a prerequisite of this item and scopes the subsequent deletion before dispatch.
