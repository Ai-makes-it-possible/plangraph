# Full CI on GitHub merge groups

The merge queue checks the combined candidate before it lands on `main`.
An affected selection can omit suites that the combined candidate needs.

On `merge_group` events, `tests.yml` runs `plangraph ci select --full` on the
queue checkout. The selector enables every suite and leaves the Rust package
list empty so the Rust jobs cover the workspace. The workflow publishes the
merge group's comparison base for jobs that read the diff.

The required `ci-gate` evaluates the job results with the comparison-base
policy. A merge group also requires `full=true` and empty affected, reuse,
duplicate and Rust package outputs. The supplementary job checks validate
the additional jobs selected for the candidate.

## Acceptance

- The workflow selector test exercises the queue, PR, push and dispatch paths
  with the Rust CLI and checks that the queue selects every suite.
- The required gate rejects a successful affected rollup on a merge group,
  rejects missing or conflicting tier outputs, and requires the Rust archive
  test job on a full run.
- A hosted queue candidate earns a successful required `ci-gate` after its
  full and supplementary jobs succeed.
