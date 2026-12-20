# LE-RESTART-PROMPT-STACKS-RESTART-LINES

- plan_source. Keeper item `plangraph:LE-RESTART-PROMPT-STACKS-RESTART-LINES` (batch p9sg digest). D-7207 and D-7250 govern the remaining Python caller.
- base commit. e75569ca387213a86155c6c1a8727b4f225d4b9a
- card SHA-256. c1fd917b74d0afe2da327aa60b5efe49b8001cf1b3307fd3715edb44465af6b5
- tree SHA-256. 704f5fd9402abb84bd9a13e2ccd85aab3e3f0b80722a81f84c44d2232d68f325
- evidence_after_deploy. Exercise consecutive recycles through the deployed lifecycle and watchdog call paths using the same source brief. Retain the outgoing prompt and verify its first line refers to the newest handoff.

## Objective

Build every recycled session prompt with exactly one current restart directive through a shared Rust renderer.

## Decision sources

The handoff and role selected by the current recycle are authoritative. `session/restart/lifecycle.rs::restart_prompt` removes only the first leading restart line. The external data checkout's `router/bin/ctx-watchdog::base_prompt` and its write at line 971 contain the other formatter. The watchdog's paragraph check misses a restart line adjacent to the role line. `docs/site-scripts-inventory.md:67` puts this caller on the Rust lifecycle migration path.

## State and ownership

The Rust renderer consumes the original bytes as UTF-8, the role and the selected handoff. Normalize the leading region only. Remove the BOM if present, leading empty lines and any number of leading lines beginning with the established restart directive, including CRLF, with or without blank separators and with either digest hint. Preserve the first substantive line and everything following it, including quoted or example restart directives within the body. Emit the existing Rust digest hint and one blank separator before a nonempty body. Accept an absent original file only where the existing minimal launch allows it. Return an explicit read error for a supplied unreadable path. Preserve role locking and stamp ownership.

## Call paths

- E1. `lifecycle.rs::launch` uses the renderer for successor, blocked recovery and boot or stalled-session re-entry that already call it. On renderer failure, use the caller's existing launch failure path and leave the previous prompt intact.
- E2. Expose `pg-spawnd session-lifecycle restart-prompt --role ROLE --handoff PATH [--original PATH] --output PATH`. Write atomically using the Rust session facilities so a failed render leaves the old output. In the router data checkout, follow up in the same rollout with `router/bin/ctx-watchdog`: delete `DIGEST_HINT`, `RESTART_LINE`, `base_prompt` and its Python composition, and leave one checked invocation of the Rust command at the actual write site. Deploy Rust first, then switch the companion caller. The data checkout is a companion change with its own path scope and review. Its sole write path for this item is router/bin/ctx-watchdog. Its acceptance is an invocation of that watchdog with an existing restart file, followed by the same Rust output assertion as the fixture.

## Reuse

Use the current Rust digest wording, role quoting and lifecycle launch shape, and the existing atomic private file writer. Store composition in the one Rust renderer called by both paths.

## Tests

- `restart_prompt_restarts_twice_without_stacking_legacy_lines` drives lifecycle launch with a fake host. Use a CRLF source whose previous directive shares the paragraph with role text, then use the generated prompt as the next source. Assert exact leading directive and preserved body.
- `restart_prompt_command_uses_the_same_bytes_and_leaves_output_on_failure` invokes the Rust CLI against mixed legacy directives, an empty body and a supplied unreadable source. Assert output parity, preservation of an in-body example, failure exit, and unchanged prior output.

## Non-goals

Watchdog restart selection, handoff validity and session ownership remain governed by the current lifecycle.

## Acceptance

Run from the checkout root.

```sh
cargo test --manifest-path rust/Cargo.toml --locked -p pg-spawnd --bin pg-spawnd restart_prompt && cargo test --manifest-path rust/Cargo.toml --locked -p pg-spawnd --test session_lifecycle restart_prompt
```
