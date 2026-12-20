# LE-FRICTION-WITHOUT-A-GATE-REPORTED-EACH-PASS

plan_source: Keeper digest and the owner’s December 3 standing order. Main already includes the check and native handoff work from 80f8ead0f, 3bb0eb9fe and 5bd811a1c.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: 457b834d315f79b04ec1cd8cd76732f719840d5f89c09aa19d914971b986bd84

tree SHA-256: 2e02c8a4970b9f77360dc9265faca48fa22382553f30d78dc77def2daa83b92f

evidence_after_deploy: Read back enabled oversight timers, run each source canary, show counts in the resume digest, verify handoff refusal, and clear the canary through a real item link or lesson acknowledgment.

## Objective

Make each pass account for untracked friction from every configured source and block handoff on unresolved or unverified findings.

## Decision sources

The base implements `friction::evaluate` with six readers: run records, push refusals, units, CI, Keeper and lessons (`friction.rs:22–119`). Native restart calls the gate at `rust/pg-spawnd/src/session/restart/cli.rs:86–101`, and the local gate tests only the local inbox (`oversight/mod.rs:185–204`). `friction.rs:141–180` currently gives run and native push incidents empty link vectors. Extend those existing decisions and the distributed collector. Use installed manifest ownership to determine which producers are expected.

## State and ownership

Each host owns its run and unit observations; the controller owns open train/part CI and external pre-push projections. Give native incidents stable producer identity from run ID, attempt and push event index; use CI run/attempt/job and host/unit for their respective sources. Do not count a mirrored run or terminal echo twice. Normalize the reason using the current signature function and carry stable item keys from verified run/CI records. An open Keeper item covers a signature via a structured link or a verified event-to-item association. A `lessons seen` row covers the signature it names, and a current inbox acknowledgment covers the exact finding. Keep counts for the last 24 hours and active failed units. A stale or incomplete producer yields a blind finding alongside available evidence. Preserve unresolved findings across an incomplete pass.

## Call paths

Use the existing scheduled evaluator and collector to produce one friction view for resume and handoff. On each pass collect expected local/remote producers and show open signatures with counts. Check required coverage freshness before a handoff accepts an empty inbox, including first boot, timer outage and disconnect. The installed handoff service and native successor must share this check before accepting or retiring the old session. Acknowledgment or linking clears the relevant open finding on the next complete observation. Reconcile the controller timer using the existing manifest installation, then record its enabled state and a current completed tick.

## Reuse

Use `friction::signature`, `open_heads::failed_jobs`, `oversight::collect`, and the existing acknowledgment and blind-state machinery. Preserve the user-manager unit selector.

## Tests

- `friction_fleet_view_counts_sources_once_and_tracks_open_item_links` drives oversight with failed/refused runs, native and external push refusals, CI and failed units. Assert deduplication, direct item tracking and explicit signature acknowledgment.
- `friction_handoff_requires_a_fresh_complete_pass` starts with an empty inbox and missing producer, checks refusal, then verifies a current complete pass still refuses an unacknowledged remote incident.
- `friction_resume_shows_actionable_and_blind_rows` drives the native digest with both valid evidence and a missing producer.

## Non-goals

The check does not create Keeper items or terminate workers. Keep the existing signature normalization and user scope. Rust code and tests only under D-7207.

## Acceptance

Run the card checks and the installed timer/hand-off canary. Link or acknowledge the injected signatures and verify the same handoff passes after a complete tick.

Integrate the resume acceptance fixture with the other site resume changes. The oversight collector owns the findings projection.
