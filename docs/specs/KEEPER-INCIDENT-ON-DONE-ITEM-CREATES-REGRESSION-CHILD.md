# KEEPER-INCIDENT-ON-DONE-ITEM-CREATES-REGRESSION-CHILD

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:KEEPER-INCIDENT-ON-DONE-ITEM-CREATES-REGRESSION-CHILD` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 11e5ae8ec056db88b3d7dfd727fbd41ef1a849cd9e4054e1720bd17e6e5577a6
- tree SHA-256. f06f61bf3123264c7e2a0ee9eee385cfe3a4ffaf0be38d8d144f85b6e6295871
- evidence_after_deploy. Read back the open child and unchanged done source after an authorized regression report. Record the response key and event sequence.

Implementation follows D-7207. The D-7358 valve allows at most ten changed Python lines per pull request and applies only to an approved merge blocker. Any remaining compatibility handoff needs the applicable authorization before implementation.

## Objective

Record an incident against a done keeper item on a linked open regression item while leaving the original done.

## Decision sources

Use the authenticated role and project checks, evidence URL validation and `incident_appended` event in `src/plangraph/keeper/store_cards.py::CardsMixin.incident`. Branch on the source row's stored lifecycle state inside the mutation. The source is the canonical project item key. Item definitions already expose `design_ref`, `slice_parent` and the `under` gate form in `src/plangraph/keeper/store_create.py::KNOWN_ITEM_FIELDS` and `:349`; resolve the questions below before treating any of these as the inherited reference.

## State and ownership

Within the keeper writer, load source and linked regressions, allocate the next unused positive suffix, and create one open item or append to the existing open regression. Serialize competing writers at the source identity and enforce the same identity on retry. Use normal definition validation, event creation and graph linkage. Commit the child, link and incident details together. Validation failure and a crash before commit leave no partial child or link. Leave state, epoch and event stream of the completed source untouched. Preserve the attribution and optional evidence with the incident.

## Call paths

The Rust CLI sends the existing incident request using the selected keeper profile. `src/plangraph/keeper/api.py:563` also reaches the store incident verb for direct HTTP clients. Bind the Rust verb at the authenticated store seam used by that route, following the daemon ready callback. Return the actual target as `key`, including when appending to the open regression. A redirected reply identifies the original with regression_of so clients can distinguish it from an unrelated response. Update the strict HTTP reply check in `rust/plangraph-cli/src/ci_watch/keeper/incident.rs::incident` so callers can accept a correctly identified redirected incident.

## Reuse

Keep the store's authorization, write, refusal, definition and event interfaces as the only ones mutating data. See `src/plangraph/keeper/store.py::_run`, `::_write`, `src/plangraph/keeper/store_create.py::CreateMixin` and `src/plangraph/keeper/events.py::fold`. Bind a native callback using `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/daemon.rs::ready`.

## Tests

Through Rust CLI plus disposable PostgreSQL Keeper, `done_incident_creates_open_linked_regression` asserts returned key, inherited fields, Why and original state. `second_incident_appends_to_open_regression` compares child identities and ordered incidents. `closed_regression_allocates_new_suffix` checks every prior link remains. `concurrent_done_incidents_converge` starts two requests and sees one child and two reports. Test a cancelled source, out-of-project L1 and rejected evidence at the HTTP door.

## Non-goals

Keep incident behavior on live items and the cancelled-item refusal. Keep review evidence, claim, waiver and done state on the source. A change to the Python handler is limited to removal or an authorized one-line delegation.

## Acceptance

Run the card's Rust command with a disposable PostgreSQL address. Read `show --json` for the source and child and verify that a second response names the same open child. Gate dispatch on answers that affect persisted link or compatibility.

## Open questions

- Which existing fields represent the inherited spec and parent? Default proposed: use `design_ref` and the original structural parent, preserving its exact kind of relationship. Option: use a resolved spec reference and a separate parent link if those are the keeper authorities.
- Where should `regression_of` persist? Default proposed: a typed replayable link through the approved keeper event-fold path, with indexed uniqueness if the storage owner requires it. Option: a versioned column and migration plus equivalent replay. Confirm the resulting files and deployment gate before implementation.
- What should a report do when the latest regression is claimed or in review? Default proposed: append to that active child. Option: allocate a new child once the active child's state differs from `open`.
- May the legacy incident body be deleted once daemon, CLI and direct-store consumers switch? Default proposed: gate deletion on the supported-runtime cutover. Option: one authorized delegation line if required for landing.
