# RL28-OPENCODE-READONLY-TOOLS

- plan_source. Supplied keeper contract, as recorded in this item's reviewed batch draft. SHA-256 da6db9ba1ea324fb547d4340d678e6175859d7d3307d427c72fd8d1acbf985e3
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 1d9e9f43fa4e17e00c8a3a341c5db6014ce4995f3a747e09a89c10c8bab67a38
- tree SHA-256. 98805a5eb15144ad633380c3af33746f3f0ebf51d175342d0468585b57c1fd81
- evidence_after_deploy. Retain one approved runtime proof against the installed OpenCode build using fixture checkout and output classifications.

## Objective

Enforce a Rust read-only OpenCode review permission policy at the actual launch boundary.

## Decision sources

D-6848 sets read-only review policy. The writer config in `rust/worker/src/harness.rs::opencode_permission_config` grants write privileges and stays specific to writers. Derive policy from the admitted review repository and configured identity. A missing classification takes the private repository profile. The pre-existing legacy policy call is at `src/plangraph/spawner/runner.py:331`.

## State and ownership

`pg-worker-core` owns the single effective read-only review policy and denies extra effective allows before launch. The native launch consumes it and uses the admitted privacy result. Classify `permission_denied` for an actual structured tool error indicating a denied action, including both a checkout write and an external path denial. A normal tool failure, command output containing the word denied, or a config refusal does not count as a harness denial.

## Call paths

Add the Rust launch validation in `rust/pg-spawnd/src/launch.rs`. The navigation item exclusively owns the legacy hook, its CLI wrapper, CLI tests, `runs.rs` finalization and the spawner runbook. Its wrapper delegates to this item's public `seat_tools` policy and consumes the same denial classifier. It lands after the shared Rust policy. That ownership applies to the existing legacy call at `src/plangraph/spawner/runner.py:331`.

## Reuse

At `rust/worker-core/src/events/opencode.rs:1`, update the module contract to allow a small shared structured tool-error classifier alongside its receive-time parser. Leave generic raw error handling with callers. Update the counter comment at `rust/worker/src/opencode_events.rs:36` to cover all structured tool permission denials. Replace its current broad text predicate at `rust/worker/src/opencode_events.rs:109` with the shared predicate. Use the owner run-monitor event path in `rust/worker-core/src/run/monitor.rs::attempt` for the native outcome.

## Entry points

- E1. Native review setup with admitted repository identity.
- E2. Native review setup with extra effective config permissions.
- E3. Native OpenCode run monitor and structured denial.
- E4. Worker OpenCode event summary.

## Tests

- X1. E1, changed. cargo target opencode_review_permissions::opencode_review_allows_checkout_reads. Asserts B1's observable result. Test label `new`. File `rust/pg-spawnd/tests/opencode_review_permissions.rs`.

- X2. E2, changed. cargo target opencode_review_permissions::opencode_review_refuses_extra_allow. Asserts B2's observable result. Test label `new`. File `rust/pg-spawnd/tests/opencode_review_permissions.rs`.

- X3. E3, changed. cargo target opencode_review_permissions::opencode_review_denies_writes_and_external_directories. Asserts B3's observable result. Test label `new`. File `rust/pg-spawnd/tests/opencode_review_permissions.rs`.

- X4. E4, changed. cargo target pg_worker::opencode_events::tests::permission_denied_counts_structured_tool_errors_only. Asserts B4's observable result. Test label `new`. File `rust/worker/src/opencode_events.rs`.

## Non-goals

Navigation owns all legacy compatibility edits. Writer privileges, unrelated provider settings and overlay-wide migration stay outside this slice.

## Acceptance

Run the native and worker Rust test commands. The approved desktop or worker fixture must prove configured checkout read allows, unexpected-allow refusal, external read and write denials and the native recorded event. Verify the legacy path after the navigation owner wires the shared API.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Drive the native launch seam with public and private fixture checkouts and compare effective permissions and configured commands. | X1 |
| B2 | E2 | Add an allow to an active config layer. Assert refusal before a fixture harness launch and no harness-denial event. | X2 |
| B3 | E3 | Drive structured denied-write and external-directory tool events through the native launch and monitor. Both record permission_denied; normal tool errors and successful output containing denial terms do not. | X3 |
| B4 | E4 | Verify the worker summary consumes the same classifier for write and external denial. A generic failed tool and normal output containing denial words leave the count unchanged. | X4 |

Run the card's `check_cmd` from the repository root.
