# LE-CLAUDE-CONDUCTOR-SESSIONS-START-GPT-RUNS-AND-WAIT

- plan_source. Supplied keeper digest for `plangraph:LE-CLAUDE-CONDUCTOR-SESSIONS-START-GPT-RUNS-AND-WAIT`.
- base commit. `38e38aaee`.
- card SHA-256. ebabc0099a68c00cc4545f46fa02245f4f3de967ca6bda28f135b4baa142a4e3
- tree SHA-256. 3d945f7a184ef1b00b10177fb2fc1490b8c10253c47fe7aa3275119004dad715
- evidence_after_deploy. Record one full fleet day of starts, acknowledged fix resumes, waits and polls by parent session. Show positive fix resumes, apply the approved baseline-derived bound and cite any resulting alert.

## Objective

Make Claude fix rounds reuse the admitted GPT writer session and expose per-parent conductor activity.

## Decision sources

D-7020 and rule 3.104 require fix-round reuse and forbid a Claude conductor waiting on delegated GPT work. Use the admitted parent session and model family from trusted launch context, indexed by item and writer run. Base already persists `parent_session` for external launch (`rust/pg-spawnd/src/session/external_run.rs:169`) and validates forwarded native resume claims in `rust/pg-spawnd/src/native_writer_remote_resume.rs:76`.

### Open questions

- Q1. What baseline defines the alert bound? Default: collect a representative fleet day with route and command attribution, present its distribution and have routing approve the limit before enabling alerts. Alternative: replay a comparable recorded baseline with equivalent coverage. Do not choose a number from the incident alone.
- Q2. How is an exception authorized? Default: typed card reason persisted in the admitted attempt and surfaced in the ledger. Alternative: an approved decision reference with the same audit fields. Confirm the reason schema and add the selected card validator path before dispatch if a new schema field is needed.

The defaults below the choices are proposals for the driver. Confirm them before dispatch and update affected paths if the selected option changes the interface.

## State and ownership

Use the run owner as the single counter writer for forwarded operations. A provisionally reserved start is serialized on parent and exact item set through admission. Concurrent retry requests reuse the recorded admission or get the same resume hint. Persist counts durably once per authorized invocation, using request correlation on forwarded retries. Count successful resume acknowledgement separately from a refused resume. Unknown parent, unsupported session reuse and conflicting item scope retain an explicit reason with no implicit identity match.

## Call paths

E1. Guard both MCP and direct spawn at the shared writer admission boundary, before creating the new run. Verify an existing resumable owned run for the same parent and item scope, and return `resume <run>` unless the card exception applies. Preserve archive/retirement and stale owner rules. B1. Count MCP status, result and ps observations and equivalent waits at their serving boundary; preserve a single completion read in the skills. Record and publish an idempotent keeper alert when the approved bound is exceeded without a resume.

## Reuse

Extend the existing `rust/pg-spawnd/src/tools.rs::dispatch`, `rust/pg-spawnd/src/runs.rs::wait` and native resume owner check. Read durable run state with the existing inventory; keep status and outcome serving on the existing protocol.

## Tests

- E1 · changed · `rust/pg-spawnd/tests/native_resume_route.rs` · `repeat_writer_spawn_names_the_resumable_run`. Drive ordinary and forwarded admission for the same item with a resumable record. Verify stable hint on concurrent requests and that a valid exception or unrelated parent can start.
- B1 · new · `rust/pg-spawnd/tests/conductor_activity.rs` · `conductor_counters_are_durable_and_alert_once_per_window`. Serve status/result/ps and a wait on fixture records, restart the reader, verify per-parent totals and a single alert with a test bound. Verify an acknowledged resume prevents the alert in the selected window.

## Non-goals

Keep the current review-family policy, writer admission priorities, completion wait primitives and status record authority.

## Acceptance

Run the card’s `check_cmd` and require each named case to run and pass. Record the live evidence listed above.

The native work assumes the admitted parent and item keys are available through the Rust spawn and forwarded resume paths. Reuse the existing native run ownership protocol. If a compatibility entry still drops those fields, resolve its Rust cutover before enforcing the gate there.

Update the mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
