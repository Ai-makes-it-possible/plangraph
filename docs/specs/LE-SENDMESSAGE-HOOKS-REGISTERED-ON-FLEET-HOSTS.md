# LE-SENDMESSAGE-HOOKS-REGISTERED-ON-FLEET-HOSTS

plan_source: sb35-1111 item contract from attended-impl-1111 on pipeline-plan-1110 orders
base commit: 7b6d3fa19
card SHA-256: aecad3a45ede373b26e66cc4ebf4a0f7c0e22a367136ecc2d3fa6e2e1de062ac
tree SHA-256: 4ceee38005d29ae3e1092844e9c833adf223d6b8ee0936681c13b787a5d4eeed
evidence_after_deploy: Retain the approved data profile revision, host install readbacks, the plan-order and plan-roadmap live probes, and the one-day inbox query.

## Objective

Activate the blocking SendMessage route hook for fleet sessions outside the project checkout.

## Decision sources

The supplied item calls for an operator or router D-id before editing fleet settings. The source registration is the single blocking `PreToolUse` SendMessage command in `.claude/settings.json` documented at `docs/rust-hooks.md:170`. Use its exact matcher, guarded command and failure mode. `deploy/manifest.toml:495` declares the executable and destination. Use `tools/hooks/install_hooks.sh --session-rust` for initial install where the release path has not supplied that executable.

## State and ownership

The data-repository owner edits `router/ops/fleet-settings.json`, the external write required by this item. It is outside the plangraph card's scope and requires its own pin, approval and change record. Install and verify the binary on all fleet hosts before activating the pinned profile. Preserve all unrelated settings. Require exactly one effective SendMessage message-route entry and no independent message-time entry on the same matcher. For sessions already running, use the approved restart procedure if they have not loaded the pinned profile. Check for duplicate effective hooks when project or user settings also apply. Use the same approved source when deploying and when updating the tracked fleet fixture.

## Call paths

`rust/pg-spawnd/src/session/settings.rs::prepare` reads the shared fleet profile and preserves its hooks when deriving cap or collector settings. `rust/pg-spawnd/src/session/mod.rs:317` passes the resulting file to Claude. Check shared and generated profiles, including session restart or respawn. Publish the shared data file through its owner. Generated launch-settings files are ephemeral outputs. The companion `docs/specs/LE-MESSAGE-ROUTE-HOOK-MERGED-BUT-NOT-INSTALLED.md` owns the host release and user-settings readback. Coordinate activation if both layers contribute a registration for the same fleet session. Sequence the shared hook documentation after LE-AFFECTED-TESTS-SELECT-DELETED-TEST-FILES if both changes are dispatched in the same phase.

## Reuse

Use `rust/pg-hook/tests/settings_registration.rs` for command execution coverage and `rust/pg-spawnd/tests/fleet_launch/dry_run.rs::check` and the existing fleet sandbox for launch-profile wiring. The work here changes the fleet profile fixture and proves propagation. The hook's diversion conditions and timestamp handling come from `docs/rust-hooks.md:125`.

## Tests

- E1, changed file `rust/pg-spawnd/tests/fleet_launch/dry_run.rs`, new test `fleet_launch_preserves_sendmessage_route_profile`. Register a named case in the custom parity test harness. Use the actual fleet CLI and fixture profile outside the project checkout. Inspect the exact settings supplied to the fake Claude process for both the lean and generated profile paths. Assert one guarded blocking message-route entry and that an unrelated hook survives generation. Verify a dry run creates no generated profile. The unmodified fixture lacks the required entry.

## Non-goals

Project hook edits, timestamp policy changes, and a separate fleet-specific hook binary.

## Acceptance

Run E1 and verify every registered fleet host can execute the binary the profile references. From live plan-order and plan-roadmap sessions, record the refusal of a message with a timestamp ten minutes from the test clock and one valid DONE line delivered to the tracked routing inbox without waking the router. Require a usable inbox offset before judging diversion. For one complete day query peer message timestamps and transport delivery timestamps in UTC. Record row count and count of body stamps later than delivery. Acceptance requires zero future-dated rows and records the observed coverage.

**Question Q1. Which authority pins the external profile?** Default: the router supplies the D-id and data-repository revision after host binary readback. Option: the operator supplies both and coordinates refresh of the live sessions.
