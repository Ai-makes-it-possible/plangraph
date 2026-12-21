# RL28-OPENCODE-READONLY-TOOLS

- plan_source. Supplied keeper contract, as recorded in this item's reviewed batch draft. SHA-256 da6db9ba1ea324fb547d4340d678e6175859d7d3307d427c72fd8d1acbf985e3
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 1e90ea84e001f695a4c1a4340b7eb6e8ec9723b20e17ef38af5b392b4910b4b5
- tree SHA-256. e4e16afe20f920dc5a1bf8c3cec0babfb32d20a4eca6eb51d148c2d78cbd697e
- evidence_after_deploy. Retain one approved runtime proof against the installed OpenCode build using fixture checkout and output classifications.

## Objective

Enforce a Rust read-only OpenCode review permission policy at the actual launch boundary.

## Decision sources

D-6848 sets read-only review policy. The writer config in `rust/worker/src/harness.rs::opencode_permission_config` grants write privileges and stays specific to writers. Derive policy from the admitted review repository and configured identity. A missing classification takes the private repository profile. The pre-existing legacy policy call is at `src/plangraph/spawner/runner.py:331`.

## State and ownership

`pg-worker-core` owns the read-only review policy and the shared denial predicate. The native launch refuses an extra effective allow before starting a child. A denial is a complete OpenCode stdout JSON event with `type` equal to `tool_use`, `part.state.status` equal to `error`, and a string `part.state.error` beginning with the ASCII case-insensitive prefix `Permission denied:` after leading whitespace, followed by a nonempty detail. The shipped external-directory example is in `rust/worker/tests/fixtures/opencode/real-permission-denied-external.jsonl:2`. A generic tool failure such as `access check denied by test fixture`, an unrelated message containing the prefix later in the string, a completion, stderr text and a config refusal do not count.

## Call paths

Validate native launch in `rust/pg-spawnd/src/launch.rs`. In `rust/worker-core/src/run/monitor.rs::attempt`, bind classification to the admitted review role, the current running OpenCode leg in `attempts` and the current job ID. Enable an attempt-local bounded stdout framer in `rust/worker-core/src/run/capture.rs::Capture`. Count complete matching events before output truncation, retaining only the count. Ignore oversized or malformed frames without parsing a suffix as a new event. Before the finish hook or retry, `rust/worker-core/src/run/finalize.rs::finish` writes `attempts[n].permission_denied` as a numeric count for the bound captured attempt and appends one `permission_denied` event with its one-based attempt index and count when nonzero. A retry starts a fresh count. This telemetry does not override the verdict or exit status. The existing completion merge at `rust/pg-spawnd/src/runs.rs:721` preserves the field. Navigation retains ownership of its legacy wrapper and finalization changes.

## Reuse

Place the shared predicate next to the OpenCode event parser in `rust/worker-core/src/events/opencode.rs`. Document this limited structured classification in its module contract. Use it from the capture path and the existing worker summary at `rust/worker/src/opencode_events.rs:109`, and update the counter comment at line 36. Pass bounded capture state to finalization and persist through the shared run record. No changes to `runs.rs` are needed for native telemetry.

## Entry points

- E1. Native review setup with admitted repository identity.
- E2. Native review setup with extra effective config permissions.
- E3. Native OpenCode run monitor and structured denial.
- E4. Worker OpenCode event summary.

## Tests

The entry marker `changed` identifies an acceptance change in the spec renderer. The tree labels the corresponding test implementation as new.

- X1. E1, changed. cargo target opencode_review_permissions::opencode_review_allows_checkout_reads. Asserts B1's observable result. File `rust/pg-spawnd/tests/opencode_review_permissions.rs`.

- X2. E2, changed. cargo target opencode_review_permissions::opencode_review_refuses_extra_allow. Asserts B2's observable result. File `rust/pg-spawnd/tests/opencode_review_permissions.rs`.

- X3. E3, changed. cargo target opencode_review_permissions::opencode_review_denies_writes_and_external_directories. Asserts B3's observable result. File `rust/pg-spawnd/tests/opencode_review_permissions.rs`.

- X4. E4, changed. cargo target pg_worker::opencode_events::tests::permission_denied_counts_structured_tool_errors_only. Asserts B4's observable result. File `rust/worker/src/opencode_events.rs`.

## Non-goals

Navigation owns all legacy compatibility edits. Writer privileges, unrelated provider settings and overlay-wide migration stay outside this slice.

## Acceptance

Run the native and worker Rust test commands. The approved desktop or worker fixture must prove configured checkout read allows, unexpected-allow refusal, external read and write denials and the native recorded event. Verify the legacy path after the navigation owner wires the shared API.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Drive the native launch seam with public and private fixture checkouts and compare effective permissions and configured commands. | X1 |
| B2 | E2 | Add an allow to an active config layer. Assert refusal before a fixture harness launch and no harness-denial event. | X2 |
| B3 | E3 | Drive structured denied-write and external-directory tool events through the native launch and monitor. Read the saved attempt row and exactly one bounded event for two denied-tool frames, including a denial that falls out of the retained output tail. Follow with a retry and check that the count does not carry over. Generic error and non-OpenCode controls stay unclassified. | X3 |
| B4 | E4 | Verify the worker summary consumes the same classifier for write and external denial. A generic error containing denied, an error containing the prefix away from its start, a completed tool and ordinary output leave the count unchanged. These negatives distinguish the prior substring predicate. | X4 |

Run the card's `check_cmd` from the repository root. Every named test must report its own passing result. A missing, filtered or ignored test fails the command.
