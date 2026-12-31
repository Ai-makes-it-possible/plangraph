# LE-LANE-TESTS-READ-THE-HOST-SHARED-CARGO-LEASE

- plan_source. Supplied item plangraph:LE-LANE-TESTS-READ-THE-HOST-SHARED-CARGO-LEASE, priority 8, review tier high. SHA-256 9256c6af763608d4a51143e0bc751781a833494bebfb680d78332679d94ef06b of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. f81cff75c38e5f8a2543ba300a8eb7672fb4db9b655c372f204a0e1cac2802d9
- tree SHA-256. 0fdf3864545892cfc43170bb8c5f8ebca601fd01c693992541c2e7a09710a4e5
- evidence_after_deploy. No deployment needed. Retain guard, contended-run and two exact pytest-node results from the offline fixture.

## Objective

Tests use isolated Cargo targets and a tree-wide guard refuses attempts to resolve or use the host’s default lease.

## Decision sources

`tests/conftest.py::isolated_build_cache` already gives each pytest case a private target. Preserve `442d0046c` and the named probe cases. `cargo_cache.rs::default_shared_target` and `lease_lock_path`, and `host_ready.py::cargo_lease`, define the default target and adjacent lock.

Fetched main 43b11372 retains those defaults and fixture paths. Keep its CI fixture selector changes and extend the existing test-source guard.

## State and ownership

Add AST checks for used Python paths rooted at `Path.home()`, `os.path.expanduser`, `Path.expanduser`, or HOME read from `os.environ`/`getenv`. Fold literal slash components across `/`, `.joinpath`, `os.path.join` and tilde expansion. In Rust recognize home_dir or env::var/var_os HOME fed to PathBuf::from, chained join, `.push` on an immediately tracked local path, or format! with a literal path. Apply the Python visitor to executed embedded Python helper source. Flag both default target and adjacent lease after normalizing segmented paths. Ignore inert strings and joins proven rooted at fixture paths. Add a runtime guard in the shared Rust target/lease resolver at resolved/physical target selection; refuse the real default and its symlink aliases in a test run while allowing explicit fixture-owned targets. Use the same policy for the remaining legacy lease entry point through a single native delegation or authorized existing adapter. Apply the guard via the test-runner boundary with an immutable fixture root so mutating target environment cannot allow the host fallback.

## Call paths

Extend `pg-policy --test-sources` to check the tree with its own visitor/prefilter. Add runtime enforcement in `cargo_cache.rs` before lease creation and exercise Python paths through the frozen pytest session and native launcher boundary. The offline integration uses a disposable pseudo-home with its default lock held by a separate fixture process, never the real host lock.

- E1. Tree-wide pg-policy test-source check.
- E2. Runtime resolver and legacy pytest probe under a held fixture default lock.

## Reuse

Reuse Tree-sitter, the Rust syn visitor and embedded Python inspection. Do not reuse `home_only_patches`’ environ/HOME/patch prefilter. Reuse default target and physical target resolution.

## Tests

- X1. E1, changed. cargo target test_sources::rejects_home_only_environment_patches. Asserts B1's observable result. Plant segmented Python, joinpath, os.path.join and embedded fixture violations plus inert and temporary controls.
- X2. E1, changed. cargo target test_sources::rejects_raw_lf_split_and_host_home_with_locations. Asserts B1's observable result. Plant Rust path constructs including push and format; retain existing checks.
- X3. E1, preserved. cargo target test_sources::repository_test_sources_are_portable. Asserts B1's observable result. Retain scan over actual test tree.
- X4. E2, changed. cargo target cargo_lease_test_isolation::resolvers_refuse_host_default_and_probe_fixtures_pass_under_contention. Asserts B2's observable result. Hold the synthetic default host lock while invoking both unchanged pytest nodes: tests/test_leg_probe_budget.py::test_abandoned_probe_lease_cannot_dispatch_after_release and tests/test_leg_probe_w1.py::test_timeout_mid_spawn_still_cancels_child. Assert explicit nonzero pytest selection, different per-test target, and a planted indirect resolution through the runtime boundary fails before lock access.

Use the card command in the implementation checkout. Record the selected test count, red on the base, and green on the implementation. Offline fixtures use synthetic inputs.

## Non-goals

Production Cargo lease ownership and existing host lock remain outside the fixture.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Used direct default paths fail with file and line. Fixture joins and inert examples pass. | X1, X2, X3 |
| B2 | E2 | Runtime resolver refuses attempts to reach the default even indirectly. Both reported probes pass under fixture lock contention. | X4 |

## Dispatch prerequisites

- Held at dispatch false

## Open questions

Pin the one-line Python-to-Rust lease boundary at implementation. If a caller requires a larger Python edit, hold that implementation for a compliant port. Ensure the runtime fixture proves both actual resolvers and the runner’s synthetic default, not only static matching.
