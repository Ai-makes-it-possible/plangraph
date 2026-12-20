# LE-CODE-NAVIGATION-DONE-ITEMS-NEVER-REACHED-THE-WRITER-HOSTS

plan_source: Keeper digest, D-6842, accepted pipeline plan v1.1 U4 and its A14 harness dependencies. Imported from worktree-pipeline-plan-1074 at 83867374a, with design corrections at 83423da02 and 01037fc87.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: 1b05b29b46125f0de4bee37ac1afc020ff54aef87dae15870b2a64a1bdbff0f3

tree SHA-256: 68acef8b26b17925bfd369cb5030cc037530ed8ec34f00eebae82989189d1eb4

evidence_after_deploy: Read back the synthetic navigation and recall canary from each installed capability row. Attach command presence, index identity, results and refusal classes without environment values.

## Objective

Provide read-only pg-ctx navigation and scoped og-memory recall in each eligible tool harness, with explicit availability in every launch brief.

## Decision sources

- Accepted plan §2 D-j, §3 U4 and §12 A14, MAP2 U4, R4, R8 and plan review r2 B22 distinguish tool availability, configured-empty recall and isolation. Derive tools from resolved leg capabilities, launch role and actual confinement. Repository review is eligible only for approved exact-head local navigation. Web research retains its credential-free profile.
- The existing `pg-ctx nav-build` produces the commit-keyed index. Pinned navigation currently opens a write-capable shared cache lock and touches entries (`rust/pg-ctx/src/nav/mod.rs:202`, `rust/pg-ctx/src/nav/cache.rs:63,104`). Add a seat-only read path taking an already validated exact index file and commit/digest from the owner descriptor. Owner copies an exact, schema-compatible index from the cache while holding its existing shared lock, validates the copy and exposes only that immutable file in the seat's read-only view. The seat reader uses the existing index decoder and lookup without cache lock, touch or fallback to another default. Verify full checkout HEAD, embedded index commit, identity and digest. Refuse alternate repo/index/query override and path escape. Missing tool, optional index or inaccessible view is an explicit absent capability. Preserve required native indexing behavior: `rust/pg-spawnd/src/native_writer_nav.rs:104` refuses on failed build and the lifecycle test in `rust/pg-spawnd/src/native_writer_nav_lifecycle_tests.rs:26` expects this on initial turn/relaunch.
- Writer project is resolved by the trusted launch owner from admitted item/repository identity. The owner selects the dedicated writer graph via the existing dedicated writer transport and runs recall behind an attempt-bound read capability. The base selects the dedicated transport for brief and submit in `rust/og-memory/src/main.rs:41–59`; `transport_config.rs::configured_transport` checks the writer graph. Route seat recall through that owner before normal CLI transport selection. Define seat-mode `og-memory recall --seat --json` with optional query/history and no caller project or endpoint. Reuse typed recall in `rust/og-memory/src/adapters.rs:47` and writer-graph read filtering. Success returns v1 JSON with `status: ok`, bound project, graph revision, saved records, retained-blocked reasons and optional history. Configured empty is success with a real revision and empty arrays. Unconfigured/transport failure exits nonzero and returns `status: unavailable`, project, null revision and sanitized reason. Scope or stale-attempt failures exit nonzero with `status: refused`. Preserve the existing operator recall commands.

## State and ownership

The launcher owns the immutable capability descriptor for run ID, attempt generation, verified checkout, role, bound project and enabled operations. Its index view lives inside the disposable seat. The launcher can remove it through normal cleanup on failure or finish. The parent owns writer transport configuration and credentials. Remove general graph settings and token paths from the native writer sandbox allowlist (`native_writer_sandbox.rs:48`, expectation at `native_writer_sandbox_tests.rs:66`) and from ordinary child profiles at their Rust launch boundary. Keep graph and other shared-service config inaccessible to the child, including via its config search/home mounts. A writer may receive only the scoped recall capability. In isolated review/web, withhold graph capability and credentials altogether.

For recall, the owner creates an attempt-local broker endpoint, a private Unix-domain socket or a local Windows named pipe with a restrictive ACL. The launcher passes only its opaque locator to the verified process group/Job Object. Tool subprocesses inherit that locator, while the broker verifies OS peer PID and birth identity and membership of the admitted live group/job before serving each request. Register membership before allowing the harness to consume the endpoint. Serve only the explicit profile verbs and the bound request generation. Close endpoints and connected peers on finish, failed start, cancel, owner loss or replacement. Retain the broker only in the owner process, including ordinary Python launches through A4's Rust checked-start wrapper. Dry runs emit capabilities without opening endpoints or allocating a view. U5 extends this endpoint contract. Optional absence is recorded in the brief, while mandatory native preparation failures keep their original refusal.

## Call paths

Call the common Rust preparer from `runs::start_prepared` after isolation, from `rust/pg-spawnd/src/review_retry.rs:444–590` after retry isolation before constructing the new RunSpec (same-leg and cross-harness), and from `native_writer_host::prepare_turn` before each real turn including resume. Pass the locator via the actual group and native session launchers. Re-derive it on any owner, run or attempt change.

The remaining Python compatibility entries converge in `src/plangraph/spawner/runner.py::Runner.spawn`, via `src/plangraph/spawner/seat_spawn.py::_launch_leg` or `src/plangraph/spawner/service.py::_continue_writer`. Put the sole Runner bridge at its pre-render spawn boundary. Under D-7207 and the D-7250 one-line port rule, delete the replaced behavior and let the same Rust operation prepare the capability and brief before hashing, budgeting and start, with final ownership binding through A4's checked-start interface. The continuation uses its actual new run ID, admitted checkout and attempt. A4 owns the planned checked-start cutover; coordinate a single compatible bridge instead of adding a second Python line. Replace the body of `opencode_isolation.py::apply_review_permissions` with one call to the Rust policy command. The direct Rust and Python entry points consume the same checked outcome. Use `Python-Edit: D-7250` for the compatibility calls.

Verify Codex, Claude, OpenCode, agy and other installed tool-capable rows at launch. Inline and web profiles report unavailable tools. They receive no shared-service access. Preserve permission denials, prompt budgets and review authorization. Affected launch inventory is E03/E06/E07/E08 for Python, E10/E11/E12/E13/E16/E18 for native or supervisor preparation and retry.

## Reuse

Reuse the equivalent writer graph and canonical transport already present in `rust/og-memory/src/transport_config.rs`, `rust/og-memory/src/http.rs::Http::is_writer_graph`, `rust/og-memory/src/writer_privacy.rs` and `rust/og-memory/tests/writer_graph.rs`. The shared implementation landed through 4edb8030c with subsequent fixes. Keep the writer path in the trusted parent and reuse `http_recall::read_snapshot`, `adapters::dispatch`, `memory_legs::inject`, the pg-ctx index decoder and the existing disposable checkout hook. Keep the native required-index regression in `native_writer_nav_lifecycle_tests.rs`. The deploy manifest already covers pg-ctx and og-memory.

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

Keep the reviewed ordering A3, A4, U4 and U5. A4 provides the checked process-start interface. U4 owns scoped read preparation and the read endpoint. U5 adds write operations and owns parity of completion-file and interactive writes. Bind the implementation to A12 and the checked-start predecessor under D-7251 if they are outside the implementation base. Coordinate the shared interfaces with LEG-BENCHMARKS-FETCHED-PER-EFFORT-AND-UTILITY-SHADOWED, WRITERS-NEVER-DIE-ON-A-WAIT and LE-PEER-MESSAGES-ROLE-ADDRESS-AND-FORWARD.

Integrate shared CLI registration after the readiness and Keeper role commands, retaining each command's distinct dispatcher arm.

## Imported review notes

The earlier draft incorporates the first and second design-review corrections at 83423da02 and 01037fc87 and cites round 2 B22. Retained decisions include a read-only exact index, configured-empty recall as a successful read, per-attempt identity and lifecycle, Windows peer binding, and tests that launch the actual nested fixer through the checked-start failure path. This rebase preserves those obligations and reuses the landed graph transport. The original branch head is 83867374a. Current batch review remains with the orchestrator.
