# HOST-PLACEMENT-CLAUDE-LIVE-PROOF

- plan_source. Supplied sb3 order from pipeline-plan-1100 via attended-impl-1101 on 2026-12-21 at 10.33 UTC. SHA-256 052b6d28eca9072654f4cc5bf197691405abe629063ed98a483183d583db64af identifies the supplied order locator, key and item title.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 36f53d82b1a986f90c9c7f167f5f63c1efdf174c7e1656e98dc501a1f6d4eb89
- tree SHA-256. 19a61845c93ed66838998aa7fc0ce51c9d53d4ae104d0ea2f35e6da6f09bd62e
- evidence_after_deploy. Attach the workspace-trust closure decision and four private run receipts identifying the two canonical placements, roles, reasons and live starts.

## Objective

Record four live Claude placement witnesses through the host registry after the operator closes workspace trust.

## Decision sources

- The supplied contract attributes the split to D-6400. Require the closure D-id for `OP-WORKSPACE-TRUST-DELL-WSL` before requesting either Claude role. The Codex live-placement item remains independent.
- The registry and fresh readiness, memory floor and role reservations determine eligible placement. Capture the eligible host set and selected reason from the actual launch, then match the worker receipt by run or numbered session identity and canonical host (`session/placement.rs::Placement::select`, `session/request.rs::Request::numbered_writer_name`, `docs/SPAWNER.md:135`).

## State and ownership

Use the launching host's numbered writer identity and existing durable session and run records. Keep the live proof matrix and trust record in the authorized private evidence destination. The public runbook records the reusable acceptance procedure. Failed, fallback, duplicate or dry-run records leave their cell unproved. End the witness sessions through their ordinary owner when the required proof is captured, subject to the live authorization.

## Call paths

- E1. `fleet-launch` with the ordinary Claude writer route and host registry (`session/request.rs`, `session/placement.rs::Placement::choose`).
- E2. The installed spawner's ordinary Claude review entry with a bound `diff_ref` (docs/SPAWNER.md and docs/host-tools.md:405).

## Reuse

Use the existing three-host rollout guidance in `docs/host-tools.md:405` and exact-head review request. Read back the recorded Claude worker start and review process/result through the recorded owner. Free-memory ordering applies among eligible hosts.

## Tests

This delivery uses four live witnesses. Existing `rust/pg-spawnd/tests/fleet_launch/records.rs` and `rust/pg-spawnd/tests/placement_spawn.rs` exercise the record and placement contracts with fixtures. The check command verifies the runbook diff.

## Non-goals

The scope covers live proof and the reusable runbook. Provider trust, registry routing, checkout transports and Codex placement are prerequisite or separate work.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| S1 | E1 | Both registered targets have a live Claude writer start and a numbered session identity allocated at launch. | judged E1: provider and placement are live / both target records carry host and reason and a Claude start / private writer receipts plus trust closure |
| S2 | E2 | Both registered targets have a Claude review that ran against its bound revision range. | judged E2: provider and placement are live / both review records carry host and reason and executed attempt evidence / private review receipts plus trust closure |

Run the card's check command. Record the live acceptance rows through the authorized rollout owner.

## Open questions

How should the second target be reached if the first remains preferred? Default option is an authorized test window in which existing readiness or role-capacity inputs make the second target eligible first under normal registry policy. The other option is a registry-resolved requested host for the second target, recorded as explicit placement and accepted only if the owner agrees it meets the free-memory clause. Do not treat a direct remote invocation as registry evidence.
