# Test fixtures that keep a run independent of its host

## Busy executable

`pg_worker_core::executable_test_support::busy::run_with_writer` starts a CLI while another
process holds the program open for writing. The CLI asks for the release on its first busy
retry only. A later retry, for example while a concurrent fork still holds the descriptor,
takes the normal retry pause. `run_with_writer_then` runs a closure after the release.

## Spawner fixture environment

`isolate` in `rust/pg-spawnd/tests/common/placement.rs` clears a fixture daemon's inherited
environment. The daemon gets a private home and configuration root, and `agy`, `claude` and
`codex` resolve to stubs that fail. Call it before setting the fixture's own variables.
`Fixture::with_host_policy` installs a private host policy.

## Dev stack script

`rust/plangraph-cli/tests/devstack_script.rs` runs `tools/devstack.sh` against fake tools. Its
`sleep` is an injected clock: the test counts poll ticks and asserts no elapsed time.

## Nextest archive store

`pg_worker_core::nextest_archive::ensure` returns the archive of one build key: workspace,
Rust source tree, toolchain, target, profile, features and Rust flags. The first caller of a key
builds it under the key's lock; the others wait and reuse it. A failed or empty build publishes
nothing. The store is owner-only, never evicts and has no caller yet: fast checks, review seats
and the lander still build as before.

## Cargo lease and state isolation

The native evidence receipt test stubs the shared Cargo lease before attempting its
fixture launch. The native writer lifecycle uses a temporary build mount, home,
and state directory. Its loopback fixture asks the kernel for a free port. The
hand-run fixture injects its temporary target, and the fleet launch peer stubs
read and write under their fixture root.

The disk runtime and disk hygiene tests create their own cache and state trees.
The main-target CLI tests supply temporary checkout and cache roots. The
push-shared-target tests exercise Python preflight boundaries and selector input
in temporary repositories.

## Writer tests with the CI executable path

On Unix, run `PG_FAST_CHECK_CI_PATH=1 plangraph fast-checks --base origin/main`
to give selected Cargo test executables `PATH=/usr/bin:/bin`. This exercises
the selected targets and filters. The runner applies the reduced PATH after
Cargo builds the tests. Tests that invoke a harness should supply their own
executable fixture.
