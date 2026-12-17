# LE-CODE-NAVIGATION-DONE-ITEMS-NEVER-REACHED-THE-WRITER-HOSTS

plan_source: Accepted pipeline plan v1.1, U4 (§3 and §12 A14). Keeper key confirmed against the captured item index.

base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main after A12, with A3 and A4 first in the shared PR, D-7251)

Start the shared PR on main with A12 included, or stack on A12's pushed head under D-7251 while it is unlanded. The recorded base commit is the source-validation baseline.

card SHA-256: 91318de1f13f7b33538bd9da8b9c3a3bbc589c80c3e7847a786969cd220e1836

tree SHA-256: 4fe031b12231e6dc1f7eb4b9edd0253b23b369b34e704eac112cdb6f12a2771f

evidence_after_deploy: Read back the synthetic navigation and recall canary from each installed capability row. Attach command presence, index identity, results and refusal classes without environment values.

## Objective

Provide read-only pg-ctx navigation and scoped og-memory recall in each eligible tool harness, with explicit availability in every launch brief.

## Decision sources

- Accepted plan §2 D-j, §3 U4 and §12 A14, MAP2 U4, R4, R8 and plan review r2 B22 distinguish tool availability, configured-empty recall and isolation. Derive tools from resolved leg capabilities, launch role and actual confinement. Repository review is eligible only for approved exact-head local navigation. Web research retains its credential-free profile.
- The existing `pg-ctx nav-build` produces the commit-keyed index. Pinned navigation currently opens a write-capable shared cache lock and touches entries (`rust/pg-ctx/src/nav/mod.rs:202`, `nav/cache.rs:63,104`). Add a seat-only read path taking an already validated exact index file and commit/digest from the owner descriptor. Owner copies an exact, schema-compatible index from the cache while holding its existing shared lock, validates the copy and exposes only that immutable file in the seat's read-only view. The seat reader uses the existing index decoder and lookup without cache lock, touch or fallback to another default. Verify full checkout HEAD, embedded index commit, identity and digest. Refuse alternate repo/index/query override and path escape. Missing tool, optional index or inaccessible view is an explicit absent capability. Preserve required native indexing behavior: `native_writer_nav.rs:104` refuses on failed build and the lifecycle test at line 26 expects this on initial turn/relaunch.
- Writer project is resolved by the trusted launch owner from admitted item/repository identity. The owner selects the dedicated writer graph via the `583d55b6b` transport slice and runs recall behind an attempt-bound read capability. Main prints human recall text at `rust/og-memory/src/main.rs:131`, and `583d55b6b` selects writer transport for brief/submit at `rust/og-memory/src/main.rs:23` in that commit. Define seat-mode `og-memory recall --seat --json` with optional query/history and no caller project or endpoint. Reuse typed recall in `rust/og-memory/src/adapters.rs:46` and writer-graph read filtering. Success returns v1 JSON with `status: ok`, bound project, graph revision, saved records, retained-blocked reasons and optional history. Configured empty is success with a real revision and empty arrays. Unconfigured/transport failure exits nonzero and returns `status: unavailable`, project, null revision and sanitized reason. Scope or stale-attempt failures exit nonzero with `status: refused`. Preserve the existing operator recall commands.

## State and ownership

The launcher owns the immutable capability descriptor for run ID, attempt generation, verified checkout, role, bound project and enabled operations. Its index view lives inside the disposable seat. The launcher can remove it through normal cleanup on failure or finish. The parent owns writer transport configuration and credentials. Remove general graph settings and token paths from the native writer sandbox allowlist (`native_writer_sandbox.rs:48`, expectation at `native_writer_sandbox_tests.rs:66`) and from ordinary child profiles at their Rust launch boundary. Keep graph and other shared-service config inaccessible to the child, including via its config search/home mounts. A writer may receive only the scoped recall capability. In isolated review/web, withhold graph capability and credentials altogether.

For recall, the owner creates an attempt-local broker endpoint, a private Unix-domain socket or a local Windows named pipe with a restrictive ACL. The launcher passes only its opaque locator to the verified process group/Job Object; tool subprocesses inherit that locator, while the broker verifies OS peer PID and birth identity and membership of the admitted live group/job before serving each request. Register membership before allowing the harness to consume the endpoint. Serve only the explicit profile verbs and the bound request generation. Close endpoints and connected peers on finish, failed start, cancel, owner loss or replacement. Retain the broker only in the owner process, including ordinary Python launches through A4's Rust checked-start wrapper. Dry runs emit capabilities without opening endpoints or allocating a view. U5 extends this endpoint contract. Optional absence is recorded in the brief, while mandatory native preparation failures keep their original refusal.

## Call paths

Call the common Rust preparer from `runs::start_prepared` after isolation, from `rust/pg-spawnd/src/review_retry.rs:443,557` after retry isolation before constructing the new RunSpec (same-leg and cross-harness), and from `native_writer_host::prepare_turn` before each real turn including resume. Pass the locator via the actual group and native session launchers. Re-derive it on any owner, run or attempt change.

The two ordinary Python paths build leg prompts at `src/plangraph/spawner/runner.py:1031` and `src/plangraph/spawner/service.py:748` and enter `Runner.spawn` via `seat_spawn::_launch_leg`. `runner.py:1101` also invokes the writer continuation, whose freshly admitted fixer calls `Runner.spawn` directly (`service.py:363–381`). Put the Rust read-tool preparer inside `Runner.spawn` after role/leg resolution and at its pre-render prompt boundary (`runner.py:191–215`), using the prepared checkout and trusted owner record for the actual attempt, including the continuation's own run ID/checkout and resolved leg. Prepare a fresh capability and availability brief before prompt hash, budget validation and stdin/argv construction. Retire the previous endpoint before the continuation starts. Scope the injected lines to the child that actually starts. A4 owns the single compatibility call at the process factory (`runner.py:488`). Extend its Rust guard to bind the prepared broker capability to the actual child before release, retaining A4's reservation/HEAD/floor checks and existing cancellation, process ownership and output. Use `Python-Edit: D-7250` for the one Rust call at the pre-render cutover and the jointly owned launch cutover. Port `apply_review_permissions` at its existing seam, exposing only the exact pinned local query form for eligible OpenCode review. A14 is optional for this slice and, once present, keeps global MCP servers disabled unless explicitly selected.

Verify Codex, Claude, OpenCode, agy and other installed tool-capable rows at launch. Inline and web profiles report unavailable tools. They receive no shared-service access. Preserve permission denials, prompt budgets and review authorization. Affected launch inventory is E03/E06/E07/E08 for Python, E10/E11/E12/E13/E16/E18 for native or supervisor preparation and retry.

## Reuse

Start on main. Apply the focused public writer graph/privacy and native writer canary changes from `583d55b6b` then `46e16fc1d` inside the U4 commit sequence. When a tranche has already landed, reuse its verified equivalent. Fold transport selection into main's existing config/loading seams and keep the writer graph selected in the trusted parent for the new recall mode. `63d492541` concerns scan/refusal and is outside this slice. Reuse `http_recall::read_snapshot`, typed `adapters::dispatch`, `memory_legs::inject`, the shared pg-ctx index decoder and the existing disposable checkout hook. The unchanged native build refusal is verified by its current lifecycle tests.

## Tests

- `indexed_review_seat_navigates_only_the_pinned_commit` drives the real `pg-ctx nav` command within the prepared seat using a non-writable index and cache. Check the symbol unique to the pinned head, unchanged file metadata, alternate-path/index and symlink rejection, and unavailable navigation when the index is absent.
- `review_retry_reprepares_read_tools_after_isolation` starts a primary and split seat, then same-leg retry and cross-harness fallback, proving the new attempt's index, role and generation and rejection of the old capability.
- `writer_seat_recall_json_distinguishes_empty_scoped_and_outage` invokes the installed recall entry point via native launch and resume. Assert JSON status/revision for configured-empty, scoped result and outage. Set conflicting ambient general graph, project and token-path values and verify the actual writer child cannot use them or widen project/scope. Keep the existing required native-build-failure test passing.
- `ordinary_cli_and_python_mcp_launch_receive_scoped_read_tools` drives ordinary CLI and Python MCP directly to fake harnesses. Assert the real tool subprocess can connect only through the per-attempt owner and the prompt reflects actual availability after preparation, including on retry.
- `fixer_continuation_prepares_fresh_capability_and_brief` drives a real CLI writer through a successful result with remaining gaps into `SpawnService._continue_writer` and its direct `Runner.spawn`. Assert the fake continuation harness sees a newly rendered capability brief and its own checkout/run generation, the old endpoint is closed and the new endpoint binds to the actual child. Exercise refusal by A4's final guard and assert neither child start nor leaked endpoint.
- `harness_read_tools_matrix_keeps_credentials_out_of_review_and_web` drives installed profiles, exercising command presence or absent-tool brief, credential and graph scope denials, stale attempt closure and preservation of existing review shell permissions.

## Non-goals

Navigation availability precedes the S4 effect trial. Retain the current approved publisher, review authorization and web isolation boundaries.

## Acceptance

Run the card's library/integration and binary-unit targets. U4 owns the optional endpoint field on `RunSpec` and its initializer updates, including the exhaustive Windows literal at `rust/worker-core/src/watch_windows_tests.rs:110`. Run `watch_recorder_start_matches_creation_filetime` on the Windows worker to preserve the process creation-record contract. The installed read canary invokes the actual `pg-ctx` and `og-memory` binaries on enrolled harness rows. Attach the sanitized availability, index identity and recall status matrix. Synthetic fixtures belong in the repository. Use `Gate-Edit: D-7247` for protected gate-path changes.

Implement A3, then A4, U4 and U5 in one batch-4 PR. A4 owns the checked process-start wrapper. U4 owns preparation and the scoped read endpoint. U5 adds write operations to that endpoint and makes completion-file and interactive memory writes share one policy.

Ship with: LEG-BENCHMARKS-FETCHED-PER-EFFORT-AND-UTILITY-SHADOWED, WRITERS-NEVER-DIE-ON-A-WAIT, LE-PEER-MESSAGES-ROLE-ADDRESS-AND-FORWARD
