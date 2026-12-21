# SPAWN-DOOR-ENFORCED

- plan_source. sb1 item contract from the attended batch order, D-6524, D-6528, rule 3.65 and one-door plan v9 step 8. SHA-256 58a6eaddf0bfc0b8c50bb2a70519299151a49a158f694b7e89f3cbdac46f6bf3
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 4771bd3979fabf80a574719921061b514079113c0d7ef3a5ff2455db65f340fd
- tree SHA-256. 83f2e773e2f4ad57a139ab6cba7124d523d48ddc20322a4b66fc8a4556ce726b
- evidence_after_deploy. Capture authorization decisions for routing and L1, shell guard and CI ratchet receipts, and an inventory showing the retired Python launcher absent from hosts.

## Objective

Enforce verified daemon launch authority and reject added alternate launchers through the active repository gate.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWN-DOOR-ENFORCED — Enforce verified daemon launch authority and reject added alternate launchers through the active repository gate. D-6524, D-6528, rule 3.65 and one-door plan v9 step 8

- D1. Apply E3 verified submitter identity before any side effect. Routing and permitted host units may start sessions subject to rule 2.5, plan-order may start worker-role launches, and L1 may submit runs. Use the trusted service credential or peer identity established by the daemon; a role string, caller environment, forwarded host or supplied marker alone has no authority.
- D2. Claude Code's Bash pre-tool-use hook blocks direct harness invocations, the Python spawner command line and fleet-launch. The daemon's verified child context receives the permitted path. Reuse the guard-hook binary's own bounded payload validation at `rust/pg-hook/src/guard_hook.rs::bash_input`. Keep the private library parser at `rust/pg-hook/src/lib.rs:1` outside this path.
- D3. Use `rust/pg-policy/src/lib.rs::check` and the existing CI invocation through `rust/pg-policy/src/main.rs` to compare added launch invocations against protected base. Check added invocations in changed existing files and service units, as well as new file paths, outside the authorized daemon source. Keep docs and test literals distinguished from executable contexts.

## State and ownership

Authorization occurs before permit, record-owner acquisition, worktree creation or process start. Record the verified submitter and reason in admission receipts without credential material. Guard denial leaves no shell process. CI reads pinned candidate and base trees and yields a stable diagnostic. Cut over after step 7, and track the remaining legacy launcher removal through an approved host inventory and rollout.

## Call paths

- E1. Declare `launch_authority` once in `rust/pg-spawnd/src/lib.rs`, exposing the narrow typed decision API to the binary. Call it from `rust/pg-spawnd/src/session/request.rs::launch` in the library and from `rust/pg-spawnd/src/serve.rs::SpawndServer` and `rust/pg-spawnd/src/spawn.rs::spawn` in the binary. The decision receives verified transported identity. Preserve the advertised fixture and carry authentication in the transport, outside caller-supplied arguments.
- E2. `.claude/settings.json` invokes `rust/pg-hook/src/guard_hook.rs`; place the launch decision behind existing Bash payload validation.
- E3. `rust/pg-policy/src/lib.rs::check` rejects added alternate launch sites through the installed Rust CI/pre-push policy path.

## Reuse

- R1. Use the daemon's existing peer/registry identity and configured host roles, the binary guard's own input facilities, and the protected-base comparison in `rust/pg-policy/src/lib.rs`. Expose the pure launch classifier from pg-policy for both consumers via the existing pg-hook dependency.

## Documentation

Mapped documentation updates cover the affected behavior in `docs/ci-gate.md`, `docs/rust-hooks.md`.

Create the listed one-rule fragments using the exact source path as the pattern. Map `rust/pg-policy/src/launch_door.rs` to `docs/guard-hooks.md`. Map `rust/pg-policy/tests/launch_door.rs` to `docs/guard-hooks.md`. Map `rust/pg-spawnd/src/launch_authority.rs` to `docs/guard-hooks.md`.

Link the launch authorization and shell guard capability to the new section in `docs/guard-hooks.md`.

Before dispatch, replace each docs-map placeholder in the card and tree with the canonical fragment path derived from the mapped source pattern by SHA-256. Recompute both spec digests after expansion. The placeholder identifies one fragment.

## Tests

- X1. E1, changed. cargo target pg-spawnd::spawn::tests::spawn_door_verifies_submitter_and_role. Asserts B1's daemon decision checks. Test files: `rust/pg-spawnd/src/spawn.rs` (changed).
- X2. E2, changed. cargo target guard_hook::spawn_door_shell_policy. Asserts B2's guard input cases. Test files: `rust/pg-hook/tests/guard_hook.rs` (changed).
- X3. E3, changed. cargo target launch_door::spawn_door_ratchet_checks_changed_invocations. Asserts B3's protected-base policy checks. Test files: `rust/pg-policy/tests/launch_door.rs` (new).

## Non-goals

- N1. No `.github` edits or new Bash policy source. The fleet-wide counter and batch reservation belong to step 9. Keep repository and host inventories read-only until cutover authorization.

## Open questions

- Which E3 verified identity is already deployed for the run and session listeners? Options are reuse the approved peer/transport binding or hold activation until the design is available. Default is hold activation until the approved binding is verifiable.
- Which external launch paths and host installations are authorized to retire in step 8 versus step 10? Options are a separate pinned manifest per phase or a single cutover after both are ready. Default is a pinned per-phase manifest.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | An ordinary L1 session launch is refused, verified routing is admitted, and authorized L1 runs reach existing placement on both fronts. | X1 |
| B2 | E2 | A Claude Code shell refuses each alternate command and the fixture's verified daemon child path is admitted. | X2 |
| B3 | E3 | Adding a Codex execution to an existing executable file or a unit that calls the Python launcher rejects the diff; the clean baseline passes. | X3 |
