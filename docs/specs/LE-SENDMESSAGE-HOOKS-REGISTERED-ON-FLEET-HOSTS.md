# LE-SENDMESSAGE-HOOKS-REGISTERED-ON-FLEET-HOSTS

plan_source: sb35-1111 item contract from attended-impl-1111 on pipeline-plan-1110 orders
base commit: 7b6d3fa19
card SHA-256: 5aaf03a955ee7896ce9bb8e52247624ed2f2c877edb042de0d49c64c9c1100b4
tree SHA-256: 3a13f234cab109a627ad335ed83cd2a675cc1a29bb66fa935ba22575d719d3a1
evidence_after_deploy: Retain the approved data profile revision and per-launch readback proving the active guarded hook, host install readbacks, the plan-order and plan-roadmap live probes, and the one-day inbox query.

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

- E1, changed file `rust/pg-spawnd/tests/fleet_launch/dry_run.rs`, new test `fleet_launch_preserves_sendmessage_route_profile`. Register the case in both the custom harness listing and its exact-name dispatch (`rust/pg-spawnd/tests/fleet_launch_parity.rs:67-91`). Use the native `pg-spawnd session` sandbox with `Launcher::Rust(None)`, which copies the tracked `rust/pg-spawnd/tests/fixtures/fleet-launch/ops-settings.json` (`rust/pg-spawnd/tests/fleet_launch/sandbox.rs:55-64`). Take the SendMessage registration solely from that tracked input. The test may adjust cap environment fields and add an unrelated hook. Use matching cap fields and compact variables for the shared profile, then mismatched cap fields for the generated profile (`rust/pg-spawnd/src/session/settings.rs:84-113`). For each successful launch, read the actual `--settings` argument from the fake Claude record (`rust/pg-spawnd/tests/fleet_launch/peers.rs:54-67`), assert the expected profile path, and inspect that file for exactly one guarded blocking message-route entry matching `.claude/settings.json` and no competing message-time entry. Assert the unrelated hook survives generation. On a fresh sandbox, verify a generated-profile dry run creates no profile and never starts Claude. With the test applied to base and the tracked input left at base, the hook assertion fails because that input contains only `env` (`rust/pg-spawnd/tests/fixtures/fleet-launch/ops-settings.json:1`).

## Non-goals

Project hook edits, timestamp policy changes, and a separate fleet-specific hook binary.

## Acceptance

Run E1 against the updated tracked fleet fixture and retain its base failure with the original tracked input. Completion requires reading the data file at the approved Git revision (`git show <approved-revision>:router/ops/fleet-settings.json`) and reading back the actual settings file passed to each live role through `--settings` (`rust/pg-spawnd/src/session/mod.rs:317`). Check that the pinned source and effective selection both carry the same guarded command with blocking failure, with one effective message-route and no competing message-time on SendMessage. Verify every registered fleet host can execute the referenced binary. Missing revision, absent entry, mismatched command, or duplicate effective registration leaves the item open even with E1 green.

From live plan-order and plan-roadmap sessions, send a message with a UTC timestamp ten minutes ahead of the test clock and record the time-guard refusal. For the diversion proof, address `SendMessage` to the live routing role and put uppercase `DONE` first in a body that passes the time guard. From the sending host, verify the inbox read by the router heartbeat has a usable offset before sending. Record the append to that inbox and the absence of a routing wake (`rust/pg-hook/src/message_route.rs:167-197`, `docs/rust-hooks.md:123-141`). For one complete day query peer message timestamps and transport delivery timestamps in UTC. Record row count and count of body stamps later than delivery. Acceptance requires zero future-dated rows and records the observed coverage.

**Question Q1. Which authority pins the external profile?** Default: the router supplies the D-id and data-repository revision after host binary readback. Option: the operator supplies both and coordinates refresh of the live sessions.
