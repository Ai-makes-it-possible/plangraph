# LE-RESTART-PROMPT-STACKS-RESTART-LINES

- plan_source. Keeper item `plangraph:LE-RESTART-PROMPT-STACKS-RESTART-LINES` (batch p9sg digest). D-7207 and D-7250 govern the remaining Python caller.
- base commit. e75569ca387213a86155c6c1a8727b4f225d4b9a
- card SHA-256. 8cf2d1a7601a8d6015ee4a1c9ecd224e9ce1f99047817a460a9c4f688f167103
- tree SHA-256. f9ac92e2a873a46a7e3e85330ae93c57d449e915d0f20086884264d216b42110
- evidence_after_deploy. Exercise consecutive recycles through the deployed lifecycle and watchdog call paths using the same source brief. Retain the outgoing prompt and verify its first line refers to the newest handoff.

## Objective

Build every recycled session prompt with exactly one current restart directive through a shared Rust renderer.

## Decision sources

The handoff and role selected by the current recycle are authoritative. `session/restart/lifecycle.rs::restart_prompt` removes only the first leading restart line. The external data checkout's `router/bin/ctx-watchdog::base_prompt` and its write at line 971 contain a second formatter. `session/restart.rs::prepare` is the third formatter: its fallback strips at most one leading directive before rebuilding the fleet preamble. The watchdog's paragraph check misses a restart line adjacent to the role line. `docs/site-scripts-inventory.md:67` puts this caller on the Rust lifecycle migration path.

## State and ownership

The Rust renderer consumes the original bytes as UTF-8, the role and the selected handoff. Normalize the leading region only. Remove the BOM if present, leading empty lines and any number of leading lines beginning with the established restart directive, including CRLF, with or without blank separators and with either digest hint. Preserve the first substantive line and everything following it, including quoted or example restart directives within the body. Emit the existing Rust digest hint and one blank separator before a nonempty body. Without `--original` and without `--minimal`, render the current directive with an empty body. With `--original PATH`, a readable empty file gives the same result, a missing file gives `original_missing`, and an unreadable or non-UTF-8 file gives `original_unreadable`. Explicit `--minimal` renders the directive with an empty body and never reads a launch-spec prompt. Reject `--minimal` combined with `--original` before opening or writing any file. Internal nonminimal launch maps an absent `prompt_file` field to the omitted-original case; a present field follows the explicit file rules. Preserve role locking and stamp ownership.

## Call paths

- E1. `lifecycle.rs::launch` uses the renderer for successor, blocked recovery and boot or stalled-session re-entry that already call it. On renderer failure, use the caller's existing launch failure path and leave the previous prompt intact.
- E2. `session/restart.rs::prepare` uses the same normalized body and directive. Keep its authoritative model, effort and caps metadata and mismatch warnings. Strip an old generated metadata preamble only when the complete fixed-order Model/Effort/Caps block appears directly after a recognized restart directive, and strip the generated warning sentence only in that block. Leave ordinary body lines matching individual metadata labels intact.
- E3. Expose `pg-spawnd session-lifecycle restart-prompt --role ROLE --handoff PATH [--original PATH | --minimal] --output PATH`. Write atomically using the Rust session facilities so a failed render leaves the old output. In the router data checkout, follow up in the same rollout with `router/bin/ctx-watchdog`: delete `DIGEST_HINT`, `RESTART_LINE`, `base_prompt` and its Python composition, and leave one checked invocation of the Rust command at the actual write site. Deploy Rust first, then switch the companion caller. The data checkout is a companion change with its own path scope and review. Its sole write path for this item is router/bin/ctx-watchdog. Its acceptance is an invocation of that watchdog with an existing restart file, followed by the same Rust output assertion as the fixture.

## Reuse

Use the current Rust digest wording, role quoting and lifecycle launch shape, and the existing atomic private file writer. Store composition in the one Rust renderer called by `lifecycle::launch`, `restart::prepare` and the watchdog command.

## Tests

- `restart_prompt_restarts_twice_without_stacking_legacy_lines` drives lifecycle launch with a fake host. Use a CRLF source whose previous directive shares the paragraph with role text, then use the generated prompt as the next source. Assert exact leading directive and preserved body through both `lifecycle::launch` and `restart::prepare`, including stale metadata in the old generated preamble.
- `restart_prompt_command_uses_the_same_bytes_and_leaves_output_on_failure` invokes the Rust CLI against mixed legacy directives, omitted original, empty file, missing and unreadable originals, minimal mode and the conflicting flags. Assert output parity, preservation of an in-body example, failure exit, and unchanged prior output.

## Non-goals

Watchdog restart selection, handoff validity and session ownership remain governed by the current lifecycle.

## Acceptance

Run from the checkout root.

```sh
cargo test --manifest-path rust/Cargo.toml --locked -p pg-spawnd --bin pg-spawnd restart_prompt && cargo test --manifest-path rust/Cargo.toml --locked -p pg-spawnd --test session_lifecycle restart_prompt
```
